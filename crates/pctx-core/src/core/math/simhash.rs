/// Computes a 64-bit SimHash over whitespace/punctuation-delimited tokens.
/// Normalized to lowercase ASCII so minor formatting/line-number differences
/// produce small Hamming distances.
pub fn simhash64(text: &str) -> u64 {
    let mut v = [0i32; 64];
    let mut has_tokens = false;

    for token in text
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|t| t.len() >= 2)
    {
        // Ignore pure numeric tokens (line numbers, timestamps) so recurring
        // diagnostics at shifted lines still cluster within Hamming <= 3.
        if token.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        has_tokens = true;
        let h = fnv1a_64_icase(token.as_bytes());
        for (bit, acc) in v.iter_mut().enumerate() {
            if (h >> bit) & 1 == 1 {
                *acc += 1;
            } else {
                *acc -= 1;
            }
        }
    }

    if !has_tokens {
        return 0;
    }

    let mut out = 0u64;
    for (bit, &acc) in v.iter().enumerate() {
        if acc > 0 {
            out |= 1u64 << bit;
        }
    }
    out
}

#[inline]
pub fn hamming_distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

#[inline]
fn fnv1a_64_icase(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for &b in bytes {
        hash ^= u64::from(b.to_ascii_lowercase());
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}
