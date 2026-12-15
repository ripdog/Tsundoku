//! Japanese: its characters, undoing inflection, and importing JMdict.

pub(crate) mod deinflect;
pub(crate) mod jmdict;

/// Whether `c` can be part of a Japanese word.
pub fn is_japanese(c: char) -> bool {
    matches!(c,
        '々' | '〆' | '〇'
        | '\u{3041}'..='\u{309F}' // hiragana
        | '\u{30A1}'..='\u{30FA}' | '\u{30FC}'..='\u{30FF}' // katakana, without ・
        | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' // kanji
        | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{323AF}')
}

/// Whether `c` is hiragana or katakana.
pub(crate) fn is_kana(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{309F}' | '\u{30A1}'..='\u{30FF}')
}

/// Whether `c` only ever follows another character in its syllable.
pub(crate) fn continues_syllable(c: char) -> bool {
    matches!(
        c,
        'ぁ' | 'ぃ'
            | 'ぅ'
            | 'ぇ'
            | 'ぉ'
            | 'ゃ'
            | 'ゅ'
            | 'ょ'
            | 'ゎ'
            | 'ァ'
            | 'ィ'
            | 'ゥ'
            | 'ェ'
            | 'ォ'
            | 'ャ'
            | 'ュ'
            | 'ョ'
            | 'ヮ'
            | 'ー'
    )
}

/// Folds katakana to hiragana, so that `テレビ` and `てれび` are the same form.
pub(crate) fn fold_kana(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{30A1}'..='\u{30F6}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_katakana_only() {
        assert_eq!(fold_kana("テレビ"), "てれび");
        assert_eq!(fold_kana("コーヒー"), "こーひー");
        assert_eq!(fold_kana("食べる"), "食べる");
    }

    #[test]
    fn knows_japanese_from_punctuation_and_other_scripts() {
        assert!("人々の大地ーカヶ".chars().all(is_japanese));
        assert!(!"、。「」・！Ａa1한　".chars().any(is_japanese));
    }
}
