//! Step 5: Seal pitches

use portal::{
    DropspotReader,
    core::{parameters::Parameters, pitch},
};

use crate::support::{
    network::{deploy, group, loopback},
    watchdog::watched,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_pitch_opens_only_for_its_group_and_at_the_dropspot_it_was_written_to() {
    watched(
        "a_pitch_opens_only_for_its_group_and_at_the_dropspot_it_was_written_to",
        |dog| async move {
            let community = deploy(4, |settings| {
                settings.community.dropspots_written_per_round = 2
            });
            let [pitcher_key, member, outsider] = {
                let mut keys = group(&community.manifest, "members", 2);
                keys.extend(group(&community.manifest, "outsiders", 1));
                <[_; 3]>::try_from(keys).unwrap()
            };
            let portal = portal::Portal::from_key(pitcher_key).unwrap();
            let pitcher = portal.pitcher(&[loopback()]).unwrap();
            let publication = pitcher.publish(pitcher.local_addresses().to_vec()).unwrap();
            let mut state = publication.state();
            dog.show("the publication", &state);
            // Only this publication writes, so a slot that holds one of its pitches holds one of
            // its pitches from then on: the reads below find each stored pitch or a later one.
            dog.reach("12 pitches stored", &mut state, |state| {
                state.writes.stored >= 12
            })
            .await;

            let parameters = Parameters::of(&community.manifest);
            let reader = DropspotReader::new(&community.manifest);
            let mut pitches = Vec::new();
            for y in 0..4 {
                let blob = dog
                    .event(&format!("a read of Dropspot {y}"), reader.read(y))
                    .await
                    .unwrap();
                for slot in blob.chunks(parameters.slot_size_bytes) {
                    assert_eq!(slot.len(), 4096);
                    let opens_at: Vec<u16> = (0..4)
                        .filter(|index| {
                            pitch::open(member.group_key(), *index, slot, &parameters).is_ok()
                        })
                        .collect();
                    assert!(
                        opens_at.is_empty() || opens_at == [y],
                        "{opens_at:?} read from {y}"
                    );
                    assert!(pitch::open(outsider.group_key(), y, slot, &parameters).is_err());
                    if !opens_at.is_empty() {
                        pitches.push(slot.to_vec());
                    }
                }
            }
            assert!(!pitches.is_empty());

            // Every byte of a pitch looks random: a chi-square over byte values stays near its
            // 255 degrees of freedom, though most of each pitch seals zero bytes.
            let mut counts = [0u64; 256];
            for byte in pitches.iter().flatten() {
                counts[usize::from(*byte)] += 1;
            }
            let total: u64 = counts.iter().sum();
            let expected = total as f64 / 256.0;
            let chi_square: f64 = counts
                .iter()
                .map(|count| (*count as f64 - expected).powi(2) / expected)
                .sum();
            assert!(
                chi_square < 400.0,
                "chi-square {chi_square} over {total} bytes"
            );
            // Each pitch draws its own salt.
            let mut salts: Vec<&[u8]> = pitches.iter().map(|pitch| &pitch[..32]).collect();
            salts.sort();
            salts.dedup();
            assert_eq!(salts.len(), pitches.len());
        },
    )
    .await;
}
