use corrector_core::Piece;

/// Words of unchanged text kept on each side of a fix.
const CONTEXT: usize = 5;

/// Cuts long stretches of unchanged text out of a preview, so that the fixes stand out.
pub fn shorten(pieces: Vec<Piece>) -> Vec<Piece> {
    let last = pieces.len().saturating_sub(1);
    let cut = |(index, piece): (usize, Piece)| {
        if piece.is_fixed {
            return piece;
        }
        let words: Vec<&str> = piece.text.split_inclusive(' ').collect();
        let (after_fix, before_fix) = (if index > 0 { CONTEXT } else { 0 }, if index < last { CONTEXT } else { 0 });
        if words.len() <= after_fix + before_fix + 1 {
            return piece;
        }
        let (start, end) = (words[..after_fix].concat(), words[words.len() - before_fix..].concat());
        Piece { text: format!("{start}\u{2026} {end}").trim_end_matches(' ').to_owned() + ending(&end), ..piece }
    };
    let mut pieces: Vec<Piece> = pieces.into_iter().enumerate().map(cut).collect();
    if let Some(first) = pieces.first_mut() {
        first.text = first.text.trim_start().to_owned();
    }
    pieces
}

/// The space before the next fix.
fn ending(text: &str) -> &'static str {
    if text.ends_with(' ') { " " } else { "" }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shortened(pieces: &[(&str, bool)]) -> String {
        let pieces = pieces.iter().map(|(text, is_fixed)| Piece { text: text.to_string(), is_fixed: *is_fixed });
        shorten(pieces.collect()).into_iter().map(|piece| piece.text).collect()
    }

    #[test]
    fn keeps_short_text_whole() {
        assert_eq!(
            shortened(&[(" a letter ", false), ("from", true), (" my friend", false)]),
            "a letter from my friend"
        );
    }

    #[test]
    fn cuts_far_away_text_but_never_a_fix() {
        let far = "one two three four five six seven eight nine ten eleven twelve ";
        assert_eq!(
            shortened(&[
                (far, false),
                ("A", true),
                (&format!(" {far}"), false),
                ("B", true),
                (&format!(" {far}"), false)
            ]),
            "\u{2026} eight nine ten eleven twelve A one two three four \u{2026} eight nine ten eleven twelve B one two three four \u{2026}"
        );
    }
}
