// SPDX-License-Identifier: BUSL-1.1
//! Step 8: Open slots

use portal::{
    DropspotReader, DropspotWriter,
    bytes::Bytes,
    core::{parameters::Parameters, pitch},
    testing::Member,
};

use crate::support::{
    network::{Discoveries, deploy, group, members, publishing},
    watchdog::watched,
};

#[test]
fn a_pitch_copied_to_another_dropspot_never_opens_there() {
    watched(|dog| async move {
        let community = deploy(2, |_| {});
        let [member] = members(&community.manifest);
        let group_key = member.key().group_key();
        let (_pitcher, publication) = publishing(&dog, &member);
        let mut state = publication.state();
        dog.reach("a pitch stored", &mut state, |state| {
            state.writes.stored >= 1
        })
        .await;
        // Once every write has an outcome, none still in flight can land on the copy.
        publication.retire();
        dog.settled("the retired publication's writes", &mut state)
            .await;

        // Only the publication wrote, and it stored a pitch, so one Dropspot holds one.
        let parameters = Parameters::of(&community.manifest);
        let reader = DropspotReader::new(&community.manifest);
        let mut held = None;
        for y in 0..2 {
            let read = dog.event("a read", reader.read(y)).await.unwrap();
            if let Some(slot) = read
                .chunks(parameters.slot_size_bytes)
                .find(|slot| pitch::open(group_key, y, slot, &parameters).is_ok())
            {
                held = Some((y, slot.to_vec()));
                break;
            }
        }
        let (y, copied) = held.expect("a Dropspot holds the stored pitch");

        // Anyone can write it to the other Dropspot, where it lands but never opens.
        let other = 1 - y;
        let writer = DropspotWriter::new(&community.manifest);
        dog.event(
            "the copy's write",
            writer.write(other, Bytes::from(copied.clone())),
        )
        .await
        .unwrap();
        let landed = dog
            .event("a read of the copy", reader.read(other))
            .await
            .unwrap();
        let slot = landed
            .chunks(parameters.slot_size_bytes)
            .find(|slot| *slot == copied)
            .expect("the copy landed");
        assert!(pitch::open(group_key, other, slot, &parameters).is_err());
    });
}

#[test]
fn another_groups_catcher_opens_nothing() {
    watched(|dog| async move {
        let community = deploy(4, |_| {});
        let [pitcher_portal] = members(&community.manifest);
        let (pitcher, publication) = publishing(&dog, &pitcher_portal);
        let mut state = publication.state();

        let dropspots = Parameters::of(&community.manifest).dropspot_count as u16;
        let mut member = Discoveries::new(&community.manifest, pitcher_portal.key(), &publication);
        member
            .opened_until(&dog, "a member pitch opened at every Dropspot", |opened| {
                (0..dropspots).all(|y| opened.iter().any(|pitch| pitch.y == y))
            })
            .await;
        // Only the publication writes, and it replaces a slot only with another member pitch, so
        // every Dropspot holds one from here on; once it settles, nothing more is written.
        publication.retire();
        dog.settled("the retired publication's writes", &mut state)
            .await;

        let outsider = Member::from_key(group(&community.manifest, "other")).catcher();
        let mut outside = dog.show("the outsider's catcher", outsider.state());
        let catch = dog
            .reach("four reads examined", &mut outside, |state| {
                state.catch.examined >= 4
            })
            .await
            .catch;
        assert_eq!(catch.opened, 0, "{catch:?}");
        assert_eq!(catch.discoveries, 0, "{catch:?}");
        assert_eq!(catch.knocks, 0, "{catch:?}");
        assert_eq!(pitcher.state().now().pitch.datagrams, 0);
    });
}
