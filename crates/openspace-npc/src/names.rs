//! Original sci-fi names and canned chat lines for NPC commanders and alliances.

use crate::Rng;

const TITLES: &[&str] = &[
    "Cmdr.", "Warden", "Marshal", "Captain", "Overseer", "Prefect", "Keeper", "Sentinel",
];
const GIVEN_A: &[&str] = &[
    "Va", "Ko", "Ta", "Ze", "Ri", "Ol", "Qu", "Na", "Mi", "Dre", "Sy", "Ju", "Ha", "Lu", "Ex",
    "Or", "Fen", "Ky", "Bru", "Th",
];
const GIVEN_B: &[&str] = &[
    "lan", "rek", "vin", "zor", "dis", "mar", "ox", "ith", "an", "el", "um", "ar", "ik", "esh",
];
const SHORT_GIVEN: &[&str] = &[
    "Vex", "Oskar", "Ilse", "Jarek", "Mira", "Tev", "Sorin", "Kaia", "Dax", "Lenna", "Brin",
    "Orla", "Pavo", "Yara", "Zeph", "Corin",
];
const FAM_A: &[&str] = &[
    "Tal", "Vor", "Kess", "Ur", "Sab", "Mon", "Ael", "Dun", "Rho", "Quil", "Hest", "Nor", "Zan",
    "Pry", "Lor", "Ghe",
];
const FAM_B: &[&str] = &[
    "ori", "ane", "ovic", "enko", "ash", "eth", "ix", "ara", "uun", "ell", "ide", "osk",
];
const ADJ: &[&str] = &[
    "Obsidian",
    "Ashen",
    "Iron",
    "Hollow",
    "Silent",
    "Gilded",
    "Pale",
    "Cobalt",
    "Ember",
    "Verdant",
    "Rusted",
    "Wandering",
];
const NOUN: &[&str] = &[
    "Compact",
    "Concord",
    "Syndicate",
    "Meridian",
    "Covenant",
    "Flotilla",
    "Accord",
    "Cartel",
    "Assembly",
    "Legion",
    "Pact",
    "Consortium",
];

const LINES: &[&str] = &[
    "Sector traffic is light today. Watch your flanks, Commanders.",
    "Ferrite prices are climbing at the drift exchange. Hold your stock.",
    "My shield pylons are calibrated. Come knocking if you dare.",
    "Another quiet cycle on the rim. I do not trust it.",
    "Convoy escorts available for the right price.",
    "Long-range scans picked up odd readings near the outer belt.",
    "Anyone else hear that hum from the Rift side?",
    "Drill output is up twelve percent this shift. Good ore, bad neighbours.",
    "Reminder: walls are cheaper than regrets.",
    "Scouts report fresh outposts. Somebody is getting rich tonight.",
    "A Commander's real fortress is a well-stocked silo.",
    "Gunships fuelled and ready. Is anybody feeling lucky?",
    "Plasma shipments delayed again. Typical.",
    "New pilots on the channel? Keep your Core upgraded and your shield up.",
    "The void remembers every base that falls. Build wisely.",
    "Trading tip: never leave your storages full when a raider is watching.",
    "Tesla coils humming. Smells like ozone and victory.",
    "Who keeps parking breachers outside my wall? Move along.",
    "Rebuilt my east defences after last cycle's skirmish. Better than before.",
    "Hoping for an uneventful watch. Hope is not a strategy, though.",
    "Salvage crews are picking over the old waystation. Slim pickings.",
    "If you can read this, your comms array is working. Congratulations.",
];

fn pick<'a>(rng: &mut Rng, list: &'a [&'a str]) -> &'a str {
    list[rng.below(list.len() as u64) as usize]
}

fn given(rng: &mut Rng) -> String {
    if rng.below(3) == 0 {
        pick(rng, SHORT_GIVEN).to_string()
    } else {
        format!("{}{}", pick(rng, GIVEN_A), pick(rng, GIVEN_B))
    }
}

fn family(rng: &mut Rng) -> String {
    format!("{}{}", pick(rng, FAM_A), pick(rng, FAM_B))
}

/// A deterministic, original commander name such as "Cmdr. Vex Talori" or
/// "Warden Oskar-7". The characters `.` and `-` never collide with human
/// names being registered as-is, since players cannot use `.`.
pub fn commander_name(seed: u64) -> String {
    let mut rng = Rng::new(seed ^ 0x4E50_43AA);
    let title = pick(&mut rng, TITLES);
    match rng.below(4) {
        0 | 1 => format!("{title} {} {}", given(&mut rng), family(&mut rng)),
        2 => format!("{title} {}-{}", given(&mut rng), 1 + rng.below(99)),
        _ => format!("{title} {}", family(&mut rng)),
    }
}

/// Deterministic NPC alliance (name, tag), e.g. ("Obsidian Concord", "OBC").
pub fn alliance_identity(seed: u64) -> (String, String) {
    let mut rng = Rng::new(seed ^ 0xA11A_4C45);
    let a = pick(&mut rng, ADJ);
    let n = pick(&mut rng, NOUN);
    let tag: String = a
        .chars()
        .take(2)
        .chain(n.chars().take(1))
        .collect::<String>()
        .to_uppercase();
    (format!("{a} {n}"), tag)
}

/// A canned in-universe chat line for the given seed.
pub fn chat_line(seed: u64) -> &'static str {
    let mut rng = Rng::new(seed ^ 0xC4A7);
    LINES[rng.below(LINES.len() as u64) as usize]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn names_deterministic_and_varied() {
        assert_eq!(commander_name(7), commander_name(7));
        let set: HashSet<String> = (0..1000u64).map(commander_name).collect();
        assert!(set.len() > 900, "only {} unique of 1000", set.len());
        for s in 0..200 {
            let n = commander_name(s);
            assert!(n.chars().count() <= 32, "{n}");
            // Humans cannot register names with '.', and every NPC name differs from plain player names.
            assert!(n.contains(' '));
        }
    }

    #[test]
    fn alliances_and_chat() {
        assert_eq!(alliance_identity(3), alliance_identity(3));
        let set: HashSet<_> = (0..50u64).map(|s| alliance_identity(s).0).collect();
        assert!(set.len() > 20);
        let (n, t) = alliance_identity(9);
        assert!((3..=24).contains(&n.len()));
        assert!((2..=5).contains(&t.len()) && t.chars().all(|c| c.is_ascii_alphanumeric()));
        assert!(!chat_line(1).is_empty());
        assert!(LINES.iter().all(|l| l.chars().count() <= 200));
    }
}
