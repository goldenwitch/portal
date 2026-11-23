//! Steps 4, 5, 8, 9, and 10 together: what a publication emits opens, counts, and knocks only
//! as the steps say.

use alloc::{vec, vec::Vec};
use core::net::SocketAddr;

use curve25519_dalek::Scalar;

use crate::{
    entropy::testing::{Failed, Seeded},
    failure::Failure,
    observe::{Discovery, Observer},
    parameters::Parameters,
    pitch::{self, Pitch, RoundData, WindowShare},
    publication::{Publication, Round},
};

const GROUP_KEY: [u8; 32] = [0x42; 32];

fn parameters() -> Parameters {
    Parameters {
        dropspot_count: 6,
        slots_per_dropspot: 4,
        slot_size_bytes: 4096,
        dropspots_written_per_round: 3,
        dropspots_read_per_poll: 2,
        window_rounds: 3,
        quorum_dropspot_count: 3,
        round_quorum_count: 2,
        round_period_ms: 100,
        knock_lifetime_ms: 1_000,
        dial_address_limit: 4,
        protocol: crate::manifest::tests::protocol(),
    }
}

fn addresses() -> Vec<SocketAddr> {
    vec![
        "192.0.2.10:7000".parse().unwrap(),
        "[2001:db8::10]:7000".parse().unwrap(),
    ]
}

fn publication(seed: u64) -> (Publication, Seeded) {
    let mut entropy = Seeded(seed);
    let publication = Publication::new(parameters(), addresses(), &mut entropy).unwrap();
    (publication, entropy)
}

/// Emits `count` rounds 100 ms apart, starting at 1000 ms.
fn rounds(publication: &mut Publication, entropy: &mut Seeded, count: u64) -> Vec<Round> {
    (0..count)
        .map(|index| {
            let now = 1_000 + 100 * index as i64;
            publication.emit(&GROUP_KEY, now, entropy).unwrap()
        })
        .collect()
}

fn open_all(rounds: &[Round]) -> Vec<Pitch> {
    rounds
        .iter()
        .flat_map(|round| &round.pitches)
        .map(|(y, slot)| pitch::open(&GROUP_KEY, *y, slot, &parameters()).unwrap())
        .collect()
}

/// Feeds `opened` to a fresh observer in order, as the opened journal appends it.
fn observe(opened: &[Pitch]) -> Vec<Discovery> {
    let mut observer = Observer::new(parameters());
    let mut discoveries = Vec::new();
    for (index, entry) in opened.iter().enumerate() {
        discoveries.extend(observer.observe(entry, &opened[..=index]));
    }
    discoveries
}

#[test]
fn the_salt_and_publication_id_widths_match_the_community_protocol() {
    for line in [
        alloc::format!("publication_id_bytes = {}", pitch::PUBLICATION_ID_BYTES),
        alloc::format!("salt_bytes = {}", pitch::SALT_BYTES),
    ] {
        assert!(
            crate::manifest::PROTOCOL_BLOCK
                .lines()
                .any(|written| written == line),
            "{line}"
        );
    }
}

#[test]
fn every_pitch_is_one_slot_and_opens_at_its_index() {
    let (mut publication, mut entropy) = publication(1);
    let rounds = rounds(&mut publication, &mut entropy, 5);
    for (r, round) in rounds.iter().enumerate() {
        assert_eq!(round.r, r as u64);
        assert_eq!(round.pitches.len(), 3);
        let mut indices: Vec<u16> = round.pitches.iter().map(|(y, _)| *y).collect();
        indices.dedup();
        assert_eq!(indices.len(), 3, "a round writes distinct Dropspots");
        for (y, slot) in &round.pitches {
            assert_eq!(slot.len(), 4096);
            let opened = pitch::open(&GROUP_KEY, *y, slot, &parameters()).unwrap();
            assert_eq!(opened.data.publication_id, *publication.id());
            assert_eq!(opened.data.r, r as u64);
            let windows: Vec<u64> = opened.data.shares.iter().map(|share| share.w).collect();
            let expected: Vec<u64> = pitch::covering_windows(r as u64, 3).unwrap().collect();
            assert_eq!(windows, expected);
        }
    }
}

#[test]
fn no_window_covers_a_round_past_the_last_a_publication_may_emit() {
    // A publication ends before round 2^64 - window_rounds (Step 4).
    let last = u64::MAX - 3;
    assert_eq!(pitch::covering_windows(last, 3), Some(last..=u64::MAX - 1));
    assert_eq!(pitch::covering_windows(last + 1, 3), None);
}

#[test]
fn a_quorum_of_dropspots_and_rounds_rebuilds_the_window() {
    let (mut publication, mut entropy) = publication(2);
    let rounds = rounds(&mut publication, &mut entropy, 3);
    let discoveries = observe(&open_all(&rounds));
    // Rounds 0..2 cover windows 2, 3, and 4; window 2 has every one of its rounds.
    let observed: Vec<u64> = discoveries.iter().map(|discovery| discovery.w).collect();
    assert!(observed.contains(&2), "{observed:?}");
    for discovery in &discoveries {
        assert_eq!(discovery.publication_id, *publication.id());
        // Opened under the rebuilt key, so only the window's own key gets them.
        assert_eq!(discovery.addresses, addresses());
    }
    // Each window is handed off once.
    let mut unique = observed.clone();
    unique.dedup();
    assert_eq!(unique, observed);
}

/// Pitches of window 2 at the given (index, round) coordinates, sealed for their index.
fn grid(coordinates: &[(u16, u64)]) -> (Publication, Vec<Pitch>) {
    let (mut publication, mut entropy) = publication(3);
    let rounds = rounds(&mut publication, &mut entropy, 3);
    let pitches = coordinates
        .iter()
        .map(|(y, r)| {
            let data = RoundData {
                publication_id: *publication.id(),
                r: *r,
                witnessed_ms: rounds[*r as usize].witnessed_ms,
                shares: pitch::covering_windows(*r, 3)
                    .unwrap()
                    .map(|w| publication.window(w).unwrap().share(*y, *r))
                    .collect(),
            };
            let slot = pitch::seal(&GROUP_KEY, *y, [*y as u8; 32], &data, &parameters()).unwrap();
            pitch::open(&GROUP_KEY, *y, &slot, &parameters()).unwrap()
        })
        .collect();
    (publication, pitches)
}

fn observes_window_2(coordinates: &[(u16, u64)]) -> bool {
    let (_, pitches) = grid(coordinates);
    observe(&pitches).iter().any(|discovery| discovery.w == 2)
}

#[test]
fn a_window_needs_both_quorums_in_any_combination() {
    // Q = 3 Dropspots and K = 2 rounds of window 2, which covers rounds 0..2.
    assert!(observes_window_2(&[(0, 0), (1, 0), (2, 1)]));
    assert!(observes_window_2(&[(5, 2), (3, 0), (4, 0)]));
    // A second pitch from one Dropspot adds nothing.
    assert!(!observes_window_2(&[(0, 0), (0, 1), (1, 2), (1, 0)]));
    // A second pitch from one round adds nothing.
    assert!(!observes_window_2(&[(0, 1), (1, 1), (2, 1), (3, 1)]));
}

#[test]
fn lingering_pitches_count_only_toward_the_windows_that_cover_their_rounds() {
    // Round 0 is covered only by window 2: three Dropspots of it and one pitch of round 3,
    // which window 2 does not cover, observe nothing.
    let (mut publication, mut entropy) = publication(4);
    let rounds = rounds(&mut publication, &mut entropy, 4);
    let opened = open_all(&[
        Round {
            r: 0,
            witnessed_ms: rounds[0].witnessed_ms,
            pitches: rounds[0].pitches.clone(),
        },
        Round {
            r: 3,
            witnessed_ms: rounds[3].witnessed_ms,
            pitches: rounds[3].pitches[..1].to_vec(),
        },
    ]);
    assert!(observe(&opened).is_empty());
}

#[test]
fn a_pitch_opens_only_at_its_index_and_only_for_its_group() {
    let (mut publication, mut entropy) = publication(5);
    let round = publication.emit(&GROUP_KEY, 1, &mut entropy).unwrap();
    let (y, slot) = &round.pitches[0];
    for other in 0..6 {
        let opened = pitch::open(&GROUP_KEY, other, slot, &parameters());
        assert_eq!(opened.is_ok(), other == *y, "index {other}");
    }
    assert_eq!(
        pitch::open(&[0x43; 32], *y, slot, &parameters()),
        Err(Failure::InvalidMessage)
    );
    for position in [0, 31, 32, 100, 4079, 4095] {
        let mut tampered = slot.clone();
        tampered[position] ^= 0x01;
        assert_eq!(
            pitch::open(&GROUP_KEY, *y, &tampered, &parameters()),
            Err(Failure::InvalidMessage),
            "byte {position}"
        );
    }
    assert_eq!(
        pitch::open(&GROUP_KEY, *y, &[0; 4096], &parameters()),
        Err(Failure::InvalidMessage)
    );
}

#[test]
fn a_pitch_malformed_after_opening_adds_nothing() {
    let (mut publication, mut entropy) = publication(6);
    publication.emit(&GROUP_KEY, 1, &mut entropy).unwrap();
    let well_formed = RoundData {
        publication_id: *publication.id(),
        r: 0,
        witnessed_ms: 1,
        shares: vec![publication.window(2).unwrap().share(0, 0)],
    };
    let seal_raw = |round_data: &[u8]| {
        let data = RoundData {
            shares: vec![],
            ..well_formed.clone()
        };
        let mut slot = pitch::seal(&GROUP_KEY, 0, [9; 32], &data, &parameters()).unwrap();
        // Re-seal the exact plaintext given, padded with zeros, under the same salt.
        let protocol = parameters().protocol;
        let key = protocol
            .pitch_key
            .mac(&GROUP_KEY, &[&0u16.to_be_bytes(), &[9; 32]]);
        let body = pitch::SALT_BYTES..slot.len() - protocol.pitch.tag_bytes();
        let mut plaintext = round_data.to_vec();
        plaintext.resize(body.len(), 0);
        let tag = protocol.pitch.seal_in_place(&key, &mut plaintext);
        slot[body.end..].copy_from_slice(&tag);
        slot[body].copy_from_slice(&plaintext);
        pitch::open(&GROUP_KEY, 0, &slot, &parameters())
    };

    let bytes = well_formed.encode(&parameters()).unwrap().to_vec();
    assert_eq!(
        seal_raw(&bytes),
        Ok(Pitch {
            y: 0,
            data: well_formed.clone()
        })
    );

    let mut nonzero_padding = bytes.clone();
    nonzero_padding.push(1);
    let mut noncanonical = bytes.clone();
    noncanonical[48..80].copy_from_slice(&[0xff; 32]);
    let missing_window = RoundData {
        r: 1,
        ..well_formed.clone()
    }
    .encode(&parameters())
    .unwrap()
    .to_vec();
    let mut short_sealed = well_formed.clone();
    short_sealed.shares[0].sealed_addresses.truncate(10);
    for variant in [
        nonzero_padding,
        noncanonical,
        missing_window,
        short_sealed.encode(&parameters()).unwrap().to_vec(),
        bytes[..40].to_vec(),
    ] {
        assert_eq!(seal_raw(&variant), Err(Failure::InvalidMessage));
    }
}

#[test]
fn sealed_pitches_look_like_random_slots() {
    let (mut publication, mut entropy) = publication(7);
    let mut counts = [0u64; 256];
    let mut total = 0u64;
    for index in 0..20 {
        for (_, slot) in publication
            .emit(&GROUP_KEY, index, &mut entropy)
            .unwrap()
            .pitches
        {
            for byte in slot {
                counts[usize::from(byte)] += 1;
                total += 1;
            }
        }
    }
    // Mostly-zero plaintext must leave no trace: a chi-square over byte values stays near its
    // 255 degrees of freedom.
    let expected = total as f64 / 256.0;
    let chi_square: f64 = counts
        .iter()
        .map(|count| {
            let difference = *count as f64 - expected;
            difference * difference / expected
        })
        .sum();
    assert!(chi_square < 400.0, "chi-square {chi_square}");
}

#[test]
fn a_round_that_does_not_fit_writes_nothing() {
    let mut tight = parameters();
    tight.window_rounds = 60;
    tight.quorum_dropspot_count = 1;
    tight.round_quorum_count = 1;
    assert_eq!(
        Publication::new(tight, addresses(), &mut Seeded(8)).err(),
        Some(Failure::CapacityExceeded)
    );

    let data = RoundData {
        publication_id: [0; 32],
        r: 0,
        witnessed_ms: 0,
        shares: (0..60)
            .map(|w| WindowShare {
                w,
                width: Scalar::ONE,
                length: Scalar::ONE,
                sealed_addresses: vec![0; 50],
            })
            .collect(),
    };
    assert_eq!(
        pitch::seal(&GROUP_KEY, 0, [0; 32], &data, &parameters()),
        Err(Failure::CapacityExceeded)
    );
}

#[test]
fn witnessed_time_moves_forward_and_entropy_failure_is_explicit() {
    let (mut publication, mut entropy) = publication(9);
    publication.emit(&GROUP_KEY, 10, &mut entropy).unwrap();
    assert_eq!(
        publication.emit(&GROUP_KEY, 10, &mut entropy).err(),
        Some(Failure::ClockUnavailable)
    );
    assert_eq!(
        publication.emit(&GROUP_KEY, 11, &mut Failed).err(),
        Some(Failure::InvalidState)
    );
    assert!(Publication::new(parameters(), addresses(), &mut Failed).is_err());
}

#[test]
fn a_restart_begins_a_new_axis_that_is_discovered_again() {
    let (mut first, mut entropy) = publication(10);
    let first_rounds = rounds(&mut first, &mut entropy, 3);
    let (mut second, mut entropy) = publication(11);
    let second_rounds = rounds(&mut second, &mut entropy, 3);
    assert_ne!(first.id(), second.id());

    let mut opened = open_all(&first_rounds);
    opened.extend(open_all(&second_rounds));
    let discoveries = observe(&opened);
    assert!(discoveries.iter().any(|d| d.publication_id == *first.id()));
    assert!(discoveries.iter().any(|d| d.publication_id == *second.id()));
}

#[test]
fn a_live_window_answers_one_knock_and_a_retired_one_none() {
    let (mut publication, mut entropy) = publication(12);
    let emitted = rounds(&mut publication, &mut entropy, 3);
    // Rounds 0 to 2 hold quorums of windows 2 and 3.
    let discoveries = observe(&open_all(&emitted));
    let knock_key = |w| {
        let discovery = discoveries.iter().find(|discovery| discovery.w == w);
        crate::knock::KnockKey::new(
            &discovery.expect("the window observed").key,
            &parameters().protocol,
        )
    };
    let pin_c = [5; 32];
    let knock = |w| knock_key(w).knock(&pin_c);

    assert!(publication.answer(&[0; 64], 1_300).is_none());
    assert!(publication.answer(&knock(2)[..63], 1_300).is_none());
    let answer = publication.answer(&knock(2), 1_300).unwrap().unwrap();
    assert_eq!((answer.w, answer.pin_c), (2, pin_c));
    let reply = answer.knock_key.reply(&pin_c, &[6; 32]);
    assert_eq!(knock_key(2).open_reply(&pin_c, &reply), Some([6; 32]));
    // The window has answered; a replayed knock gets nothing.
    assert_eq!(
        publication.answer(&knock(2), 1_300).unwrap().err(),
        Some(Failure::KnockRejected)
    );
    // Another publication's windows do not know its key.
    let mut other = Publication::new(parameters(), addresses(), &mut Seeded(13)).unwrap();
    rounds(&mut other, &mut Seeded(14), 3);
    assert!(other.answer(&knock(3), 1_300).is_none());

    // Window 2's last round is round 2, so it lives until knock_lifetime_ms after that round's
    // witnessed time; window 3's last round has not come, so it lives on.
    let witnessed = emitted[2].witnessed_ms;
    publication.forget(witnessed + 999);
    assert!(publication.window(2).is_some());
    publication.forget(witnessed + 1_000);
    assert!(publication.window(2).is_none());
    assert!(publication.window(3).is_some());
    // Round 3, window 3's last, starts its knock lifetime.
    let last = publication
        .emit(&GROUP_KEY, witnessed + 1_000, &mut entropy)
        .unwrap();
    let ends = last.witnessed_ms + 1_000;
    assert!(publication.answer(&knock(3), ends - 1).unwrap().is_ok());
    publication.forget(ends);
    assert!(publication.window(3).is_none());
}
