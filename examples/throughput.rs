//! Parsing speed without a window: `cargo run --release --example throughput FILE...`

use std::time::Instant;

use cinder::config::Config;
use cinder::term::{Size, Term};

fn main() {
    for path in std::env::args().skip(1) {
        let data = std::fs::read(&path).expect("cannot read the file");
        let size = Size {
            cols: 140,
            rows: 37,
            cell_w: 9,
            cell_h: 18,
        };
        let mut term = Term::new(size, &Config::default());
        let mut parser = vte::Parser::new();
        let start = Instant::now();
        for chunk in data.chunks(64 * 1024) {
            parser.advance(&mut term, chunk);
        }
        let seconds = start.elapsed().as_secs_f64();
        println!("{path}: {:.0} MB/s", data.len() as f64 / 1e6 / seconds);
    }
}
