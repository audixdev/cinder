use vte::Parser;

use super::cell::ColorKind;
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
    Parser::new().advance(t, s.as_bytes());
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
    let config = Config {
        scrollback: 3,
        ..Config::default()
    };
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
    assert_eq!(t.take_title().as_deref(), Some("a;b"));
    assert_eq!(t.take_title(), None);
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
    let mut parser = Parser::new();
    let mut frame = Frame::default();
    for _ in 0..200_000 {
        parser.advance(&mut t, PIECES[rand(PIECES.len())].as_bytes());
        match rand(200) {
            0 => {
                let (cols, rows) = (1 + rand(20), 1 + rand(8));
                resize(&mut t, cols, rows);
            }
            1 => t.scroll_view(rand(20) as isize - 10),
            2 => t.snapshot(&mut frame),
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
