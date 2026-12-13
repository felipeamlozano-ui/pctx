use std::collections::BTreeSet;

/// Splits identifiers (`snake_case`, `camelCase`, `PascalCase`, paths) into
/// normalized lowercase tokens for code-aware FTS5 indexing.
pub fn split_code_identifiers(input: &str) -> String {
    let mut tokens: BTreeSet<String> = BTreeSet::new();

    for raw in input.split(|c: char| !c.is_alphanumeric() && c != '_') {
        if raw.is_empty() {
            continue;
        }
        let lower_raw = raw.to_ascii_lowercase();
        if lower_raw.len() >= 2 {
            tokens.insert(lower_raw);
        }

        // Split on underscores
        for part in raw.split('_') {
            if part.is_empty() {
                continue;
            }
            let lower_part = part.to_ascii_lowercase();
            if lower_part.len() >= 2 {
                tokens.insert(lower_part);
            }

            // Split camelCase / PascalCase boundaries
            let mut cur = String::new();
            let chars: Vec<char> = part.chars().collect();
            for i in 0..chars.len() {
                let ch = chars[i];
                let prev_lower = i > 0 && chars[i - 1].is_ascii_lowercase();
                let next_lower = i + 1 < chars.len() && chars[i + 1].is_ascii_lowercase();
                let is_upper = ch.is_ascii_uppercase();

                if i > 0 && is_upper && (prev_lower || next_lower) && !cur.is_empty() {
                    let lc = cur.to_ascii_lowercase();
                    if lc.len() >= 2 {
                        tokens.insert(lc);
                    }
                    cur.clear();
                }
                cur.push(ch);
            }
            if cur.len() >= 2 {
                tokens.insert(cur.to_ascii_lowercase());
            }
        }
    }

    tokens.into_iter().collect::<Vec<_>>().join(" ")
}

/// Converts a free-text or identifier query into a safe FTS5 MATCH expression.
/// Avoids FTS5 syntax errors on punctuation, dashes, colons, or operators.
pub fn build_fts_query(raw: &str) -> String {
    let mut terms: BTreeSet<String> = BTreeSet::new();

    for piece in raw.split(|c: char| !c.is_alphanumeric() && c != '_') {
        if piece.is_empty() {
            continue;
        }
        let expanded = split_code_identifiers(piece);
        for tok in expanded.split_whitespace() {
            if tok.len() >= 2 {
                // Quote each token so FTS5 reserved words (AND, OR, NOT, NEAR) are safe literals
                terms.insert(format!("\"{tok}\"*"));
            }
        }
    }

    if terms.is_empty() {
        return String::new();
    }

    terms.into_iter().collect::<Vec<_>>().join(" OR ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_snake_and_camel_case() {
        let out = split_code_identifiers("UserAuthToken get_session_state src/brain/store.rs");
        assert!(out.contains("user"));
        assert!(out.contains("auth"));
        assert!(out.contains("token"));
        assert!(out.contains("session"));
        assert!(out.contains("state"));
        assert!(out.contains("userauthtoken"));
    }

    #[test]
    fn fts_query_handles_special_chars_safely() {
        let q = build_fts_query("NOT auth-token: v2.0 (test)");
        assert!(q.contains("\"auth\"*"));
        assert!(q.contains("\"token\"*"));
        assert!(q.contains("\"not\"*"));
        assert!(q.contains(" OR "));
    }
}
