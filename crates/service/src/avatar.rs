//! What stands for a person who has no photo: their initial on one of four colours (docs/DESIGN.md).

/// The first letter or digit of `name`, capitalised.
pub fn initial(name: &str) -> String {
    name.chars()
        .find(|c| c.is_alphanumeric())
        .map_or_default(|c| c.to_uppercase().collect())
}

/// Which of `avatar-1` to `avatar-4` an address is drawn on: a hash of the lowercased address that
/// stays the same across runs and builds (FNV-1a).
pub fn tint(address: &str) -> u8 {
    let hash = address
        .to_lowercase()
        .bytes()
        .fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
    hash.to_le_bytes()[0] % 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_address_always_gets_the_same_tint() {
        assert_eq!(tint("ada@example.org"), tint("ada@example.org"));
        assert_eq!(tint("Ada@Example.ORG"), tint("ada@example.org"));
        let tints = [
            "barbara@example.org",
            "ada@example.org",
            "bob@example.org",
            "hedy@example.org",
        ]
        .map(tint);
        assert_eq!(tints, [0, 1, 2, 3]);
    }

    #[test]
    fn tints_spread_over_all_four_labels() {
        let mut counts = [0; 4];
        for n in 0..400 {
            counts[usize::from(tint(&format!("sender{n}@example.org")))] += 1;
        }
        assert!(counts.iter().all(|&count| count > 60), "{counts:?}");
    }

    #[test]
    fn an_avatar_shows_the_first_letter_capitalised() {
        assert_eq!(initial("ada Lovelace"), "A");
        assert_eq!(initial("\"Grace\" <grace@example.org>"), "G");
        assert_eq!(initial("élodie"), "É");
        assert_eq!(initial("(no sender)"), "N");
        assert_eq!(initial(""), "");
    }
}
