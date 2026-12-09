pub fn normalize_text(input: &str) -> String {
    let mut result = String::with_capacity(input.len());

    for ch in input.chars() {
        // Strip invisible characters and zero-width spaces
        match ch {
            '\u{200B}'..='\u{200F}' // Zero-width spaces & marks
            | '\u{202A}'..='\u{202E}' // LTR/RTL embedding & overrides
            | '\u{2060}'..='\u{206F}' // Word joiners
            | '\u{FEFF}'              // Zero-width no-break space (BOM)
            | '\u{00AD}'              // Soft hyphen
            => continue,
            _ => {}
        }

        // Map Latin homoglyphs to Cyrillic lookalikes
        let mapped = match ch {
            'a' | 'A' => 'а',
            'b' => 'ь',
            'B' => 'в',
            'c' | 'C' => 'с',
            'e' | 'E' => 'е',
            'h' | 'H' => 'н',
            'k' | 'K' => 'к',
            'm' | 'M' => 'м',
            'o' | 'O' => 'о',
            'p' | 'P' => 'р',
            't' | 'T' => 'т',
            'x' | 'X' => 'х',
            'y' | 'Y' => 'у',
            'r' => 'г',
            // Circled / fullwidth / math stylized letters
            'ⓐ' | '🅐' | '𝒶' | '𝓪' => 'а',
            'ⓑ' | '🅑' | '𝒷' | '𝓫' => 'б',
            'ⓒ' | '🅒' | '𝒸' | '𝓬' => 'с',
            'ⓔ' | '🅔' | 'ℯ' | '𝓮' => 'е',
            'ⓚ' | '🅚' | '𝓀' | '𝓴' => 'к',
            'ⓞ' | '🅞' | 'ℴ' | '𝓸' => 'о',
            'ⓡ' | '🅡' | '𝓇' | '𝓻' => 'р',
            'ⓢ' | '🅢' | '𝓈' | '𝓼' => 'с',
            'ⓣ' | '🅣' | '𝓉' | '𝓽' => 'т',
            'ⓧ' | '🅧' | '𝓍' | '𝔁' => 'х',
            'ⓨ' | '🅨' | '𝓎' | '𝔂' => 'у',
            _ => ch.to_lowercase().next().unwrap_or(ch),
        };

        result.push(mapped);
    }

    result
}
