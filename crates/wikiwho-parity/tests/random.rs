//! Parity with the Python reference on random page histories.
//!
//! `random.jsonl.zst` was made with
//! `scripts/reference_fuzz.py --wikiwho <checkout> --seed 2026 --pages 500`.

use wikiwho_parity::Random;

#[test]
fn random_histories_match_the_reference() {
    let file = include_bytes!("random.jsonl.zst");
    let text = String::from_utf8(zstd::decode_all(&file[..]).unwrap()).unwrap();
    let pages: Vec<&str> = text.lines().collect();
    assert_eq!(pages.len(), 500);
    std::thread::scope(|scope| {
        for part in 0..8 {
            let pages = &pages;
            scope.spawn(move || {
                for (number, line) in pages.iter().enumerate().skip(part).step_by(8) {
                    // Storing often should not be left to one thread.
                    Random::parse(line).unwrap().check(number / 8).unwrap();
                }
            });
        }
    });
}
