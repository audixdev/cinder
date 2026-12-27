use super::cell::{Color, ColorKind};
use super::graphics::Pixels;
use super::selection::Unit;
use super::*;

fn term(cols: usize, rows: usize) -> Term {
    Term::new(
        Size {
            cols,
            rows,
            cell_w: 10,
            cell_h: 20,
        },
        &Config::default(),
    )
}

fn feed(t: &mut Term, s: &str) {
    Stream::default().advance(t, s.as_bytes());
}

fn run(cols: usize, rows: usize, s: &str) -> Term {
    let mut t = term(cols, rows);
    feed(&mut t, s);
    t
}

fn resize(t: &mut Term, cols: usize, rows: usize) {
    t.resize(Size {
        cols,
        rows,
        cell_w: 10,
        cell_h: 20,
    });
}

fn cursor(t: &Term) -> (usize, usize) {
    (t.cursor.x, t.cursor.y)
}

fn replies(t: &mut Term) -> String {
    String::from_utf8(t.take_replies()).unwrap()
}

#[test]
fn wraps_only_when_the_next_character_arrives() {
    let mut t = run(5, 3, "12345");
    assert_eq!(cursor(&t), (4, 0));
    feed(&mut t, "\r\nab");
    assert_eq!(t.visible_text(), "12345\nab");
    let t = run(5, 3, "123456");
    assert_eq!(t.visible_text(), "12345\n6");
    assert!(t.grid[0].wrapped);
    assert_eq!(run(5, 3, "\x1b[?7l1234567").visible_text(), "12347");
}

#[test]
fn moves_and_erases() {
    assert_eq!(run(10, 3, "hello\x1b[3D\x1b[K").visible_text(), "he");
    assert_eq!(run(10, 3, "hello\x1b[1;3H\x1b[1K").visible_text(), "   lo");
    assert_eq!(run(10, 3, "a\r\nb\r\nc\x1b[2;1H\x1b[J").visible_text(), "a");
    assert_eq!(run(10, 3, "abcdef\x1b[1;2H\x1b[2P").visible_text(), "adef");
    assert_eq!(run(10, 3, "abc\x1b[1;2H\x1b[2@").visible_text(), "a  bc");
    assert_eq!(
        run(10, 3, "abcdef\x1b[1;2H\x1b[2X").visible_text(),
        "a  def"
    );
    assert_eq!(cursor(&run(10, 3, "\x1b[99;99H")), (9, 2));
    assert_eq!(cursor(&run(20, 3, "a\tb")), (9, 0));
    assert_eq!(run(10, 2, "x\x1b[3b").visible_text(), "xxxx");
}

#[test]
fn scroll_region_stays_inside_its_bounds() {
    let t = run(5, 4, "1\r\n2\r\n3\r\n4\x1b[2;3r\x1b[3;1H\nx");
    assert_eq!(t.visible_text(), "1\n3\nx\n4");
    assert_eq!(t.history_len(), 0);
    let t = run(5, 4, "1\r\n2\r\n3\r\n4\x1b[2;3r\x1b[2;1H\x1bM");
    assert_eq!(t.visible_text(), "1\n\n2\n4");
    let t = run(5, 4, "1\r\n2\r\n3\r\n4\x1b[2;1H\x1b[M");
    assert_eq!(t.visible_text(), "1\n3\n4");
    let t = run(5, 4, "1\r\n2\r\n3\r\n4\x1b[2;1H\x1b[L");
    assert_eq!(t.visible_text(), "1\n\n2\n3");
}

#[test]
fn keeps_scrollback_and_a_steady_view() {
    let mut t = run(5, 2, "1\r\n2\r\n3\r\n4");
    assert_eq!(t.history_len(), 2);
    t.scroll_view(1);
    assert_eq!(t.visible_text(), "2\n3");
    feed(&mut t, "\r\n5");
    assert_eq!(t.visible_text(), "2\n3");
    t.scroll_view(100);
    assert_eq!(t.visible_text(), "1\n2");
    t.scroll_to_bottom();
    assert_eq!(t.visible_text(), "4\n5");
}

#[test]
fn scrollback_is_limited() {
    let mut config = Config::default();
    config.scrollback.lines = 3;
    let mut t = Term::new(
        Size {
            cols: 5,
            rows: 1,
            ..Size::default()
        },
        &config,
    );
    feed(&mut t, "1\r\n2\r\n3\r\n4\r\n5\r\n6");
    assert_eq!(t.history_len(), 3);
    t.scroll_view(9);
    assert_eq!(t.visible_text(), "3");
}

#[test]
fn alternate_screen_restores_the_primary() {
    let mut t = run(10, 3, "shell\x1b[?1049h\x1b[Hvim\r\n\n\n\n");
    assert!(t.is_alt());
    assert_eq!(t.history_len(), 0);
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(t.visible_text(), "shell");
    assert_eq!(cursor(&t), (5, 0));
}

#[test]
fn reads_colours_in_every_form() {
    let kind = |s: &str| {
        let t = run(5, 1, &format!("{s}x"));
        t.grid[0].cells[0].fg.kind()
    };
    assert_eq!(kind("\x1b[31m"), ColorKind::Indexed(1));
    assert_eq!(kind("\x1b[95m"), ColorKind::Indexed(13));
    assert_eq!(kind("\x1b[38;5;200m"), ColorKind::Indexed(200));
    assert_eq!(kind("\x1b[38;2;1;2;3m"), ColorKind::Rgb(1, 2, 3));
    assert_eq!(kind("\x1b[38:2::1:2:3m"), ColorKind::Rgb(1, 2, 3));
    assert_eq!(kind("\x1b[38:2:1:2:3m"), ColorKind::Rgb(1, 2, 3));
    assert_eq!(kind("\x1b[31;58;2;4;5;6m"), ColorKind::Indexed(1));
    assert_eq!(kind("\x1b[31m\x1b[m"), ColorKind::Default);
    let t = run(5, 1, "\x1b[4:3;1mx");
    assert_eq!(t.grid[0].cells[0].underline(), 3);
    assert!(t.grid[0].cells[0].has(flag::BOLD));
}

#[test]
fn erasing_keeps_the_background_colour() {
    let t = run(5, 1, "\x1b[44m\x1b[K");
    assert_eq!(t.grid[0].cells[4].bg.kind(), ColorKind::Indexed(4));
}

#[test]
fn wide_characters_take_two_cells() {
    let mut t = run(5, 2, "日本語");
    assert_eq!(t.visible_text(), "日本\n語");
    assert!(t.grid[0].cells[4].has(flag::WRAP_SPACER));
    // Overwriting half of one removes the other half.
    feed(&mut t, "\x1b[1;2Hx");
    assert_eq!(t.visible_text(), " x本\n語");
    // As does deleting half.
    feed(&mut t, "\x1b[1;4H\x1b[P");
    assert!(
        t.grid[0]
            .cells
            .iter()
            .all(|c| !c.has(flag::WIDE | flag::SPACER))
    );
}

#[test]
fn line_drawing_set() {
    assert_eq!(run(5, 1, "\x1b(0lqk\x1b(Bq").visible_text(), "┌─┐q");
}

#[test]
fn answers_queries() {
    let mut t = run(80, 24, "ab\x1b[6n\x1b[5n\x1b[c\x1b[16t\x1b[14t\x1b[18t");
    assert_eq!(
        replies(&mut t),
        "\x1b[1;3R\x1b[0n\x1b[?62;22c\x1b[6;20;10t\x1b[4;480;800t\x1b[8;24;80t"
    );
    feed(&mut t, "\x1b[?2026$p\x1b[?25$p\x1b[?9999$p");
    assert_eq!(replies(&mut t), "\x1b[?2026;2$y\x1b[?25;1$y\x1b[?9999;0$y");
    // Kitty keyboard queries must not be read as "restore cursor".
    feed(&mut t, "\x1b[5;5H\x1b[?u\x1b[>1u");
    assert_eq!(cursor(&t), (4, 4));
}

#[test]
fn sets_queries_and_resets_colours() {
    let mut t = run(
        5,
        1,
        "\x1b]11;#010203\x07\x1b]11;?\x07\x1b]4;1;rgb:ff/00/00;1;?\x1b\\",
    );
    assert_eq!(
        replies(&mut t),
        "\x1b]11;rgb:0101/0202/0303\x07\x1b]4;1;rgb:ffff/0000/0000\x1b\\"
    );
    feed(&mut t, "\x1b]111\x07\x1b]104\x07");
    assert!(t.palette == t.theme);
}

#[test]
fn title_keeps_semicolons_and_drops_controls() {
    let mut t = run(5, 1, "\x1b]2;a;b\x07");
    assert_eq!(t.take_events().title.as_deref(), Some("a;b"));
    assert_eq!(t.take_events().title, None);
}

#[test]
fn synchronized_updates_hold_back_drawing() {
    let mut frame = Frame::default();
    let mut t = run(5, 1, "a\x1b[?2026h\rb");
    // The picture from before the update is drawn once, then nothing.
    assert!(t.draw_frame(&mut frame));
    assert_eq!(frame.cells[0].ch, 'a');
    assert!(!t.drawable() && !t.draw_frame(&mut frame));
    feed(&mut t, "\x1b[?2026l");
    assert!(t.draw_frame(&mut frame));
    assert_eq!(frame.cells[0].ch, 'b');
    // Back-to-back updates still produce pictures.
    feed(&mut t, "\x1b[?2026h\rc\x1b[?2026l\x1b[?2026h\rd");
    assert!(t.draw_frame(&mut frame));
    assert_eq!(frame.cells[0].ch, 'c');
}

#[test]
fn narrowing_and_widening_gives_back_the_same_text() {
    let mut t = run(10, 4, "abcdefghij\r\n12345\r\n$ ");
    resize(&mut t, 4, 8);
    assert_eq!(t.visible_text(), "abcd\nefgh\nij\n1234\n5\n$");
    assert_eq!(cursor(&t), (2, 5));
    resize(&mut t, 10, 4);
    assert_eq!(t.visible_text(), "abcdefghij\n12345\n$");
    assert_eq!(cursor(&t), (2, 2));
}

#[test]
fn rewraps_wide_characters() {
    let mut t = run(6, 3, "a日本語");
    resize(&mut t, 4, 3);
    assert_eq!(t.visible_text(), "a日\n本語");
    resize(&mut t, 7, 3);
    assert_eq!(t.visible_text(), "a日本語");
    resize(&mut t, 1, 3);
    resize(&mut t, 7, 3);
}

#[test]
fn changing_height_moves_lines_through_the_scrollback() {
    let mut t = run(5, 4, "1\r\n2\r\n3\r\n4");
    resize(&mut t, 5, 2);
    assert_eq!((t.visible_text().as_str(), t.history_len()), ("3\n4", 2));
    resize(&mut t, 5, 4);
    assert_eq!(
        (t.visible_text().as_str(), t.history_len()),
        ("1\n2\n3\n4", 0)
    );
}

#[test]
fn growing_a_cleared_screen_does_not_pull_old_lines_back() {
    let mut t = run(5, 2, "1\r\n2\r\n3\r\n4\x1b[H\x1b[2J$");
    resize(&mut t, 5, 3);
    assert_eq!(t.visible_text(), "$");
    resize(&mut t, 7, 4);
    assert_eq!(t.visible_text(), "$");
    assert_eq!(cursor(&t), (1, 0));
}

#[test]
fn resizing_under_the_alternate_screen_reflows_the_primary() {
    let mut t = run(8, 3, "abcdefgh\r\n$ \x1b[?1049h");
    resize(&mut t, 4, 3);
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(t.visible_text(), "abcd\nefgh\n$");
    assert_eq!(cursor(&t), (2, 2));
}

/// Random bytes biased towards escape sequences, mixed with resizes: nothing
/// a program prints may panic or leave a row with the wrong width.
#[test]
fn survives_garbage() {
    const PIECES: &[&str] = &[
        "\x1b[",
        "\x1b]",
        "\x1b",
        ";",
        "?",
        "0",
        "1",
        "7",
        "49",
        "1049",
        "65535",
        "h",
        "l",
        "m",
        "H",
        "J",
        "K",
        "L",
        "M",
        "P",
        "@",
        "S",
        "T",
        "X",
        "r",
        "b",
        "A",
        "B",
        "C",
        "D",
        "日",
        "x",
        "\r\n",
        "\n",
        "\t",
        "\x08",
        "é",
        "🙂",
        "\x1b[?6h",
        "\x1b[4h",
        "\x1bM",
        "\x1b7",
        "\x1b8",
        "\x1b[2;3r",
        "\x1b_Ga=T,f=24,s=2,v=2,c=3,r=2;AAAAAAAAAAAAAAAA\x1b\\",
        "\u{301}",
        "\u{200d}",
        "\u{fe0f}",
        "🇳",
        "\x1b]8;;http://x\x07",
        "long text that wraps around",
        "\x1b[?1049h",
        "\x1b[?1049l",
        "\x1bc",
    ];
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut rand = move |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let mut t = term(12, 5);
    let mut stream = Stream::default();
    let mut frame = Frame::default();
    for _ in 0..200_000 {
        stream.advance(&mut t, PIECES[rand(PIECES.len())].as_bytes());
        match rand(200) {
            0 => {
                let (cols, rows) = (1 + rand(20), 1 + rand(8));
                resize(&mut t, cols, rows);
            }
            1 => t.scroll_view(rand(20) as isize - 10),
            2 => t.snapshot(&mut frame),
            3 => {
                let (y, x) = (rand(9), rand(21));
                let point = t.point(y, x, x);
                t.select(point, [Unit::Character, Unit::Word, Unit::Line][rand(3)]);
            }
            4 => drop((
                t.selected_text(),
                t.link_at(rand(t.size.rows), rand(t.size.cols)),
            )),
            _ => {}
        }
        assert!(t.cursor.x < t.size.cols && t.cursor.y < t.size.rows);
        let row = &t.grid[t.cursor.y];
        assert!(row.cells[row.used..].iter().all(|&c| c == Cell::BLANK));
    }
    for row in t.grid.iter().chain(&t.other) {
        assert_eq!(row.cells.len(), t.size.cols);
        assert!(row.cells[row.used..].iter().all(|&c| c == Cell::BLANK));
    }
}

#[test]
fn text_and_sequences_may_be_cut_anywhere() {
    let text =
        "aé日🙂\x1b[31mred\x1b]2;tïtle\x07\x1b_Gi=1,a=q,s=1,v=1,f=24;AAAA\x1b\\\x1b[mx\u{301}ÿ";
    let mut bytes = text.as_bytes().to_vec();
    // Invalid bytes become replacement characters.
    bytes.extend_from_slice(b"\xff\xe6\x97y");
    let mut whole = term(40, 3);
    Stream::default().advance(&mut whole, &bytes);
    assert_eq!(whole.visible_text(), "aé日🙂redx\u{301}ÿ\u{fffd}\u{fffd}y");
    let answer = replies(&mut whole);
    assert_eq!(answer, "\x1b_Gi=1;OK\x1b\\");
    for size in 1..bytes.len() {
        let mut cut = term(40, 3);
        let mut stream = Stream::default();
        bytes.chunks(size).for_each(|c| stream.advance(&mut cut, c));
        assert_eq!(cut.visible_text(), whole.visible_text(), "chunks of {size}");
        assert_eq!(cut.grid[0].cells, whole.grid[0].cells, "chunks of {size}");
        assert_eq!(cut.take_events().title.as_deref(), Some("tïtle"));
        assert_eq!(replies(&mut cut), answer, "chunks of {size}");
    }
}

#[test]
fn graphics_commands_end_an_unfinished_string() {
    let mut t = run(
        20,
        1,
        "\x1b]2;never ends\x1b_Gi=1,a=q,s=1,v=1,f=24;AAAA\x1b\\ok",
    );
    assert_eq!(t.visible_text(), "ok");
    assert!(replies(&mut t).ends_with(";OK\x1b\\"));
}

#[test]
fn joins_characters_into_symbols() {
    let widths = |s: &str| {
        let t = run(20, 1, &format!("{s}|"));
        assert_eq!(t.visible_text(), format!("{s}|"));
        t.cursor.x - 1
    };
    assert_eq!(widths("e\u{301}"), 1);
    assert_eq!(widths("👨\u{200d}👩\u{200d}👧"), 2);
    assert_eq!(widths("👍🏽"), 2);
    assert_eq!(widths("🇳🇱"), 2);
    assert_eq!(widths("🇳🇱🇧🇪"), 4);
    assert_eq!(widths("❤\u{fe0f}"), 2);
    assert_eq!(widths("❤"), 1);
    // In the last column there is no room to grow, but nothing breaks.
    assert_eq!(run(1, 1, "❤\u{fe0f}").visible_text(), "❤\u{fe0f}");
    // Accents without a letter are dropped.
    assert_eq!(run(5, 1, "\u{301}a").visible_text(), "a");
}

#[test]
fn joined_text_survives_scrolling_and_rewrapping() {
    let mut t = run(4, 2, "ae\u{301}bcde\u{301}\r\n\n\n");
    t.scroll_view(9);
    assert_eq!(t.visible_text(), "ae\u{301}bc\nde\u{301}");
    resize(&mut t, 8, 2);
    t.scroll_view(9);
    assert_eq!(t.visible_text(), "ae\u{301}bcde\u{301}");
}

#[test]
fn underline_colour_and_link_are_kept_beside_the_cells() {
    let t = run(
        9,
        1,
        "\x1b[4;58;5;3ma\x1b[59mb\x1b]8;id=1;http://x\x1b\\cd\x1b]8;;\x1b\\e",
    );
    let row = &t.grid[0];
    let extra = |x: usize| row.extra(&row.cells[x]);
    assert_eq!(extra(0).unwrap().underline, Color::indexed(3));
    assert_eq!(extra(1), None);
    assert_eq!(extra(3).unwrap().link.as_ref().unwrap().uri, "http://x");
    assert_eq!(extra(4), None);
    assert_eq!(row.extras.len(), 2);
}

#[test]
fn finds_links_under_the_pointer() {
    let t = run(
        10,
        4,
        "go http://a.org/xyz now\r\n\x1b]8;;http://b\x07link\x1b]8;;\x07",
    );
    assert_eq!(t.link_at(0, 0), None);
    let hit = t.link_at(1, 2).unwrap();
    assert_eq!(hit.uri, "http://a.org/xyz");
    assert_eq!(hit.cells, [(0, 3, 10), (1, 0, 9)]);
    assert_eq!(t.link_at(3, 1).unwrap().cells, [(3, 0, 4)]);
    assert_eq!(t.link_at(3, 5), None);
}

fn select(t: &mut Term, unit: Unit, from: (usize, usize), to: (usize, usize)) -> Option<String> {
    let (a, b) = (t.point(from.0, from.1, from.1), t.point(to.0, to.1, to.1));
    t.select(a, unit);
    t.extend_selection(b);
    t.selected_text()
}

#[test]
fn selects_characters_words_and_lines() {
    let mut t = run(10, 4, "one two-3 four five\r\nsix  \r\n日本 x");
    let mut get = |unit, from, to| select(&mut t, unit, from, to).unwrap_or_default();
    assert_eq!(get(Unit::Character, (0, 1), (0, 1)), "");
    assert_eq!(get(Unit::Character, (0, 1), (0, 5)), "ne t");
    assert_eq!(get(Unit::Character, (0, 5), (0, 1)), "ne t");
    // Joined where the line was wrapped, split where it really ended.
    assert_eq!(get(Unit::Character, (0, 8), (2, 10)), "3 four five\nsix");
    assert_eq!(get(Unit::Word, (0, 5), (0, 5)), "two-3");
    assert_eq!(get(Unit::Word, (1, 1), (1, 1)), "four");
    assert_eq!(get(Unit::Word, (3, 1), (3, 1)), "日本");
    assert_eq!(get(Unit::Line, (1, 3), (1, 3)), "one two-3 four five");
}

#[test]
fn selection_follows_its_text_and_goes_when_it_changes() {
    let mut t = run(10, 3, "one\r\ntwo\r\nthree");
    assert_eq!(select(&mut t, Unit::Word, (0, 0), (0, 0)).unwrap(), "one");
    feed(&mut t, "\r\nfour\r\nfive");
    assert_eq!(t.selected_text().unwrap(), "one");
    t.scroll_view(2);
    let mut frame = Frame::default();
    t.snapshot(&mut frame);
    let marked = frame.cells.iter().filter(|c| c.has(flag::SELECTED)).count();
    assert_eq!(marked, 3);
    t.scroll_to_bottom();
    select(&mut t, Unit::Word, (0, 0), (0, 0));
    feed(&mut t, "\x1b[1;1Hx");
    assert_eq!(t.selected_text(), None);
}

#[test]
fn clipboard_requests() {
    let mut t = run(5, 1, "\x1b]52;c;aGk=\x07\x1b]52;p;aGk\x07\x1b]52;c;?\x07");
    let events = t.take_events();
    assert_eq!(events.copy, [(false, "hi".to_string())]);
    assert_eq!(events.paste_request, Some(false));
}

#[test]
fn reports_settings_and_capabilities() {
    let mut t = run(
        5,
        3,
        "\x1b[1;4:3;38;2;1;2;3m\x1bP$qm\x1b\\\x1b[5 q\x1bP$q q\x1b\\",
    );
    assert_eq!(
        replies(&mut t),
        "\x1bP1$r0;1;4:3;38:2::1:2:3m\x1b\\\x1bP1$r5 q\x1b\\"
    );
    feed(&mut t, "\x1bP+q436f;6162\x1b\\");
    assert_eq!(replies(&mut t), "\x1bP1+r436f=323536\x1b\\\x1bP0+r\x1b\\");
}

#[test]
fn theme_changes_leave_program_colours_alone() {
    let mut t = run(5, 1, "\x1b]11;#010203\x07");
    let mut config = Config::default();
    config.palette.bg = crate::color::Rgb(9, 9, 9);
    config.palette.fg = crate::color::Rgb(8, 8, 8);
    config.scrollback.lines = 0;
    t.configure(&config);
    assert_eq!(t.palette.bg, crate::color::Rgb(1, 2, 3));
    assert_eq!(t.palette.fg, crate::color::Rgb(8, 8, 8));
    feed(&mut t, "\x1b]111\x07");
    assert_eq!(t.palette.bg, crate::color::Rgb(9, 9, 9));
}

// ---- Graphics. Cells are 10 by 20 pixels. ----

fn pixels(n: usize) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(vec![7u8; n])
}

/// A command that shows an RGB image.
fn show(keys: &str, w: usize, h: usize) -> String {
    format!(
        "\x1b_Ga=T,f=24,s={w},v={h}{keys};{}\x1b\\",
        pixels(w * h * 3)
    )
}

fn spots(t: &Term) -> Vec<(i32, i32, u32, u32)> {
    t.pictures()
        .iter()
        .map(|p| (p.x, p.y, p.width, p.height))
        .collect()
}

#[test]
fn shows_images_and_moves_the_cursor_past_them() {
    let t = run(20, 6, &format!("ab{}", show("", 25, 30)));
    assert_eq!(spots(&t), [(20, 0, 25, 30)]);
    assert_eq!(cursor(&t), (5, 1));
    let t = run(20, 6, &show(",C=1,c=4,r=2,X=3,Y=5", 25, 30));
    assert_eq!(spots(&t), [(3, 5, 40, 40)]);
    assert_eq!(cursor(&t), (0, 0));
    // One side given: the other keeps the proportions.
    assert_eq!(
        spots(&run(20, 6, &show(",C=1,c=5", 25, 30))),
        [(0, 0, 50, 60)]
    );
    let t = run(20, 6, &show(",x=5,y=10,w=10,h=15", 25, 30));
    assert_eq!(t.pictures()[0].source, (5, 10, 10, 15));
}

#[test]
fn takes_images_in_chunks() {
    let data = pixels(4 * 4 * 3);
    let (a, b) = data.split_at(20);
    let mut t = run(
        20,
        5,
        &format!("\x1b_Ga=T,f=24,s=4,v=4,i=7,m=1;{a}\x1b\\\x1b_Gm=1;{b}\x1b\\\x1b_Gm=0;\x1b\\"),
    );
    assert_eq!(replies(&mut t), "\x1b_Gi=7;OK\x1b\\");
    assert_eq!(t.pictures()[0].image.data.as_ref().unwrap()[..], [7u8; 48]);
}

#[test]
fn reports_problems_unless_told_to_be_quiet() {
    let error = |command: &str| replies(&mut run(20, 5, &format!("\x1b_G{command}\x1b\\")));
    assert!(error("a=T,i=1,f=24,s=9,v=9;AAAA").contains("ENODATA"));
    assert!(error("a=T,i=1,f=24,s=0,v=9;AAAA").contains("EINVAL"));
    assert!(error("a=T,i=1,f=24,s=99999,v=99999;AAAA").contains("EINVAL"));
    assert!(error("a=T,i=1,f=24,s=1,v=1;!!!!").contains("base64"));
    assert!(error("a=T,i=1,f=100;AAAA").contains("EBADPNG"));
    assert!(error("a=p,i=5").contains("ENOENT"));
    assert!(error("a=f,i=5").contains("ENOTSUP"));
    assert!(error("a=T,i=1,t=f,f=24,s=1,v=1;L2Rldi96ZXJv").contains("EPERM"));
    assert!(error("a=T,i=1,t=s,f=24,s=1,v=1;L2EvYg==").contains("EINVAL"));
    assert_eq!(error("a=p,i=5,q=2"), "");
    assert_eq!(error("a=q,i=5,q=1,f=24,s=1,v=1;AAAA"), "");
    assert_eq!(error("a=p"), "");
}

#[test]
fn keeps_numbered_images_and_places_them_again() {
    let mut t = run(20, 5, &show(",I=3,p=1", 10, 20));
    assert_eq!(replies(&mut t), "\x1b_Gi=1,I=3,p=1;OK\x1b\\");
    feed(&mut t, "\x1b[3;3H\x1b_Ga=p,i=1,p=1,q=2\x1b\\");
    assert_eq!(spots(&t), [(20, 40, 10, 20)]);
    feed(
        &mut t,
        "\x1b_Ga=p,i=1,p=2,q=2\x1b\\\x1b_Ga=d,d=i,i=1,p=1\x1b\\",
    );
    assert_eq!(t.pictures().len(), 1);
    feed(&mut t, "\x1b_Ga=d\x1b\\");
    assert!(t.pictures().is_empty() && !t.graphics.is_empty());
    feed(&mut t, "\x1b_Ga=d,d=I,i=1\x1b\\");
    assert!(t.graphics.is_empty());
}

#[test]
fn video_frames_replace_each_other() {
    let mut t = run(20, 5, "\x1b[?1049h");
    for _ in 0..10 {
        feed(&mut t, "\x1b[1;1H");
        feed(&mut t, &show(",C=1,q=2", 40, 40));
    }
    assert_eq!((t.pictures().len(), t.graphics.uids().count()), (1, 1));
    // Something see-through or smaller on top hides nothing.
    let small = show(",C=1", 10, 10);
    feed(&mut t, &small);
    assert_eq!(t.pictures().len(), 2);
    feed(&mut t, "\x1b_Ga=d\x1b\\");
    assert!(t.graphics.is_empty());
}

#[test]
fn images_scroll_with_the_text() {
    let mut t = run(20, 4, &show(",C=1", 10, 20));
    feed(&mut t, "\x1b[4;1H\n\n");
    assert!(t.pictures().is_empty());
    t.scroll_view(2);
    assert_eq!(spots(&t), [(0, 0, 10, 20)]);
    // Inside a scroll region they move with it, and vanish at its edge.
    let mut t = run(
        20,
        4,
        &format!("\x1b[2;4r\x1b[3;1H{}\x1b[4;1H", show(",C=1", 10, 20)),
    );
    feed(&mut t, "\n");
    assert_eq!(spots(&t), [(0, 20, 10, 20)]);
    feed(&mut t, "\n");
    assert!(t.graphics.is_empty());
    // Below a region that feeds the scrollback they stay in place.
    let mut t = run(
        20,
        4,
        &format!("\x1b[4;1H{}\x1b[1;2r\x1b[2;1H\n", show(",C=1", 10, 20)),
    );
    assert_eq!(spots(&t), [(0, 60, 10, 20)]);
    feed(&mut t, "\x1b[2J");
    assert!(t.graphics.is_empty());
}

#[test]
fn images_stay_with_their_text_when_resizing() {
    let mut t = run(8, 4, &format!("abcdefgh\r\n{}", show(",C=1", 10, 20)));
    resize(&mut t, 4, 4);
    assert_eq!(spots(&t), [(0, 40, 10, 20)]);
    resize(&mut t, 8, 4);
    assert_eq!(spots(&t), [(0, 20, 10, 20)]);
}

#[test]
fn images_belong_to_one_screen() {
    let mut t = run(20, 4, &show(",C=1", 10, 20));
    feed(&mut t, "\x1b[?1049h");
    assert!(t.pictures().is_empty());
    feed(&mut t, &show(",C=1", 30, 20));
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(spots(&t), [(0, 0, 10, 20)]);
}

#[test]
fn reads_shared_memory_the_way_mpv_sends_it() {
    use base64::Engine;
    let name = format!("/cinder-test-{}", std::process::id());
    let encoded = base64::engine::general_purpose::STANDARD.encode(&name);
    let mut t = term(20, 4);
    for value in [1u8, 2] {
        use rustix::shm::{Mode, OFlags};
        let flags = OFlags::CREATE | OFlags::EXCL | OFlags::RDWR;
        let fd = rustix::shm::open(&name, flags, Mode::RUSR | Mode::WUSR).unwrap();
        std::io::Write::write_all(&mut std::fs::File::from(fd), &[value; 12]).unwrap();
        // mpv says m=1, more to come, but never sends anything more.
        feed(
            &mut t,
            &format!("\x1b_Ga=T,t=s,f=24,s=2,v=2,C=1,q=2,m=1;{encoded}\x1b\\"),
        );
        let pictures = t.pictures();
        assert_eq!(pictures.len(), 1);
        assert_eq!(pictures[0].image.pixels, Pixels::Rgb);
        assert_eq!(pictures[0].image.data.as_ref().unwrap()[..], [value; 12]);
    }
    // Reading it removes it, so nothing is left behind.
    assert!(rustix::shm::unlink(&name).is_err());
}
