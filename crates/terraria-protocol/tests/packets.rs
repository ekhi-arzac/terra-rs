use bytes::{Bytes, BytesMut};
use proptest::prelude::*;
use terraria_protocol::{
    Appearance, Equipment, Error, Frame, GREETING, MAX_BUFFS, MAX_FRAME, NetworkText, Packet,
    PlayerPlatform, ServerInfo, Vitals,
};

fn frame(id: u8, payload: &[u8]) -> Frame {
    Frame {
        id,
        payload: Bytes::copy_from_slice(payload),
    }
}

#[test]
fn quick_stack_uses_directional_bounded_slot_lists() {
    let request = Packet::QuickStack {
        slots: vec![10, 700],
        by_category: true,
    };
    let upload = frame(85, &[2, 0, 0, 0, 10, 0, 188, 2, 1]);
    assert_eq!(Packet::decode_client(&upload).unwrap(), request);
    assert!(Packet::decode(&upload).is_err());
    assert_eq!(&request.encode().unwrap()[3..], &upload.payload[..]);

    let blocked = frame(85, &[1, 0, 0, 0, 2, 0]);
    assert_eq!(
        Packet::decode(&blocked).unwrap(),
        Packet::QuickStackBlocked(vec![2])
    );
    assert!(Packet::decode_client(&blocked).is_err());
    for count in [-1i32, 241] {
        assert!(matches!(
            Packet::decode_client(&frame(85, &count.to_le_bytes())),
            Err(Error::Invalid(_))
        ));
    }
}

#[test]
fn chest_craft_module_uses_7bit_lists_and_directional_responses() {
    use terraria_protocol::{ChestCraft, CraftIngredient};
    let request = Packet::ChestCraft(ChestCraft {
        ingredients: vec![CraftIngredient {
            item_or_group: 1_000_025,
            amount: 130,
        }],
        chests: vec![128, -1],
    });
    let upload = frame(
        82,
        &[
            12, 0, 1, 0x59, 0x42, 0x0f, 0, 130, 1, 2, 128, 1, 255, 255, 255, 255, 15,
        ],
    );
    assert_eq!(Packet::decode_client(&upload).unwrap(), request);
    assert_eq!(&request.encode().unwrap()[3..], &upload.payload[..]);
    assert!(Packet::decode(&upload).is_err());
    for (flag, approved) in [(0, false), (1, true)] {
        let response = frame(82, &[12, 0, flag]);
        let packet = Packet::ChestCraftResult(approved);
        assert_eq!(Packet::decode(&response).unwrap(), packet);
        assert_eq!(&packet.encode().unwrap()[3..], &response.payload[..]);
        assert!(Packet::decode_client(&response).is_err());
    }
    for malformed in [
        &[12, 0, 128][..],
        &[12, 0, 255, 255, 255, 255, 16],
        &[12, 0, 65, 0, 0, 0, 0, 1, 0],
        &[12, 0, 1, 9, 0, 0, 0, 0, 0],
        &[12, 0, 0, 2, 0],
    ] {
        assert!(Packet::decode_client(&frame(82, malformed)).is_err());
    }
}

fn examples() -> Vec<(Packet, u8, Vec<u8>)> {
    let a = Appearance {
        player: 3,
        skin: 2,
        voice: 4,
        pitch: -0.5,
        hair: 9,
        name: "é".into(),
        hair_dye: 7,
        hidden_accessories: 258,
        hidden_misc: 6,
        colors: [[1, 2, 3]; 7],
        difficulty_flags: 4,
        torch_cart_flags: 16,
        permanent_upgrades: 80,
    };
    let mut appearance = vec![3, 2, 4, 0, 0, 0, 0xbf, 9, 2, 0xc3, 0xa9, 7, 2, 1, 6];
    appearance.extend([1, 2, 3].repeat(7));
    appearance.extend([4, 16, 80]);
    let vitals = Vitals {
        player: 3,
        current: -10,
        maximum: 300,
    };
    vec![
        (
            Packet::Hello(GREETING.into()),
            1,
            b"\x0bTerraria329".to_vec(),
        ),
        (
            Packet::Kick(NetworkText::key("LegacyMultiplayer.4")),
            2,
            b"\x02\x13LegacyMultiplayer.4\0".to_vec(),
        ),
        (
            Packet::AssignSlot {
                player: 0,
                special: false,
            },
            3,
            vec![0, 0],
        ),
        (Packet::Appearance(a), 4, appearance),
        (Packet::RequestSign([2199, 232]), 46, vec![151, 8, 232, 0]),
        (Packet::HitSwitch([2199, 232]), 59, vec![151, 8, 232, 0]),
        (
            Packet::LiquidUpdate(terraria_protocol::LiquidUpdate {
                position: [2198, 232],
                amount: 0,
                kind: terraria_binary::tiles::Liquid::Water,
            }),
            48,
            vec![150, 8, 232, 0, 0, 0],
        ),
        (
            Packet::LiquidBatch(vec![
                terraria_protocol::LiquidUpdate {
                    position: [2198, 232],
                    amount: 200,
                    kind: terraria_binary::tiles::Liquid::Water,
                },
                terraria_protocol::LiquidUpdate {
                    position: [2215, 232],
                    amount: 200,
                    kind: terraria_binary::tiles::Liquid::Shimmer,
                },
            ]),
            82,
            vec![0, 0, 2, 0, 232, 0, 150, 8, 200, 0, 232, 0, 167, 8, 200, 3],
        ),
        (
            Packet::SignText {
                index: 2,
                position: [2199, 232],
                text: "←\n".into(),
                player: 4,
                flags: 0,
            },
            47,
            vec![2, 0, 151, 8, 232, 0, 4, 226, 134, 144, 10, 4, 0],
        ),
        (
            Packet::ProjectileSync(terraria_protocol::ProjectileSync {
                key: terraria_protocol::ProjectileKey {
                    spawner: 0,
                    index: 0,
                    generation: 2,
                },
                position: [33750., 2500.],
                velocity: [8., 0.],
                kind: 1,
                ai: [Some(1.25), Some(2.25), Some(0.5)],
                banner: Some(1),
                damage: Some(7),
                knockback: Some(1.5),
                original_damage: Some(8),
            }),
            27,
            vec![
                0, 0, 8, 0, 0, 214, 3, 71, 0, 64, 28, 69, 0, 0, 0, 65, 0, 0, 0, 0, 1, 0, 127, 1, 0,
                0, 160, 63, 0, 0, 16, 64, 1, 0, 7, 0, 0, 0, 192, 63, 8, 0, 0, 0, 0, 63,
            ],
        ),
        (
            Packet::ProjectileRemove(terraria_protocol::ProjectileRemove {
                key: terraria_protocol::ProjectileKey {
                    spawner: 0,
                    index: 0,
                    generation: 2,
                },
                position: [33760., 2505.],
            }),
            29,
            vec![0, 0, 8, 0, 0, 224, 3, 71, 0, 144, 28, 69],
        ),
        (
            Packet::PlayerHurt(terraria_protocol::PlayerHurt {
                player: 0,
                reason: terraria_protocol::DeathReason {
                    other: Some(0),
                    ..Default::default()
                },
                damage: 20,
                direction: 0,
                critical: false,
                pvp: false,
                dodgeable: false,
                immunity_slot: -1,
            }),
            117,
            vec![0, 8, 0, 20, 0, 1, 0, 255],
        ),
        (
            Packet::PlayerDeath(terraria_protocol::PlayerDeath {
                player: 0,
                reason: terraria_protocol::DeathReason {
                    other: Some(0),
                    ..Default::default()
                },
                damage: 99,
                direction: 0,
                pvp: false,
            }),
            118,
            vec![0, 8, 0, 99, 0, 1, 0],
        ),
        (
            Packet::PlayerDeath(terraria_protocol::PlayerDeath {
                player: 2,
                reason: terraria_protocol::DeathReason {
                    player: Some(1),
                    npc: Some(4),
                    projectile: Some(901),
                    other: Some(0),
                    projectile_type: Some(3),
                    item: Some(5),
                    prefix: Some(6),
                    custom: Some("ouch".into()),
                },
                damage: 34,
                direction: -1,
                pvp: true,
            }),
            118,
            vec![
                2, 255, 1, 0, 4, 0, 133, 3, 0, 3, 0, 5, 0, 6, 4, 111, 117, 99, 104, 34, 0, 0, 1,
            ],
        ),
        (Packet::SetDeadAppearance(4), 135, vec![4]),
        (Packet::PlayerTeam { player: 4, team: 5 }, 45, vec![4, 5]),
        (
            Packet::PlayerPvp {
                player: 13,
                hostile: true,
            },
            30,
            vec![13, 1],
        ),
        (
            Packet::UseTimeDial {
                player: 2,
                dusk: false,
            },
            51,
            vec![2, 3],
        ),
        (
            Packet::UseTimeDial {
                player: 3,
                dusk: true,
            },
            51,
            vec![3, 6],
        ),
        (
            Packet::Equipment(Equipment {
                player: 3,
                slot: 989,
                stack: 99,
                prefix: 4,
                item: 4000,
                flags: 3,
            }),
            5,
            vec![3, 0xdd, 3, 99, 0, 4, 0xa0, 15, 3],
        ),
        (Packet::RequestWorld, 6, vec![]),
        (Packet::Life(vitals), 16, vec![3, 246, 255, 44, 1]),
        (Packet::RequestPassword, 37, vec![]),
        (Packet::Password("abc".into()), 38, b"\x03abc".to_vec()),
        (Packet::Mana(vitals), 42, vec![3, 246, 255, 44, 1]),
        (
            Packet::Buffs {
                player: 3,
                types: vec![258, 4],
            },
            50,
            vec![3, 2, 1, 4, 0, 0, 0],
        ),
        (Packet::ClientUuid("xyz".into()), 68, b"\x03xyz".to_vec()),
        (
            Packet::Loadout {
                player: 3,
                index: 2,
                hidden_accessories: 256,
            },
            147,
            vec![3, 2, 0, 1],
        ),
        (Packet::HostToken("abc".into()), 161, b"\x03abc".to_vec()),
        (
            Packet::ServerInfo(ServerInfo {
                port: 18890,
                world: "Oracle".into(),
                host: "ekhilaptop".into(),
                width: 4200,
                crimson: true,
                difficulty: 0,
                capacity: 8,
                players: 0,
                note: String::new(),
                mapped_address: None,
            }),
            163,
            b"\xca\x49\0\0\x06Oracle\x0aekhilaptoph\x10\x01\0\0\0\0\x08\0\0\0".to_vec(),
        ),
        (
            Packet::PlayerPlatform(PlayerPlatform {
                player: 3,
                platform: 5,
                id: "123".into(),
                name: "Ada".into(),
                host: false,
            }),
            164,
            b"\x03\x05\x03123\x03Ada\0".to_vec(),
        ),
    ]
}

#[test]
fn layouts_round_trip_and_reject_truncation_and_trailing_bytes() {
    assert!(Packet::decode_client(&frame(48, &[1, 0, 1, 0, 255, 4])).is_err());
    assert!(Packet::decode_client(&frame(82, &[0, 0, 0, 0])).is_err());
    assert!(Packet::decode(&frame(82, &[0, 0, 255, 255])).is_err());
    assert!(Packet::decode_client(&frame(117, &[0, 0, 20, 0, 1, 0, 6])).is_err());
    assert!(Packet::decode_client(&frame(117, &[0, 0, 20, 0, 3, 0, 255])).is_err());
    assert!(Packet::decode_client(&frame(117, &[255, 0, 20, 0, 1, 0, 255])).is_err());
    assert_eq!(
        Packet::decode_client(&frame(51, &[2, 1])),
        Err(Error::Unknown(51))
    );
    assert!(Packet::decode_client(&frame(45, &[3, 6])).is_err());
    assert!(Packet::decode_client(&frame(29, &[0, 0, 8, 0, 0, 0, 192, 127, 0, 0, 0, 0])).is_err());
    assert!(Packet::decode_client(&frame(29, &[0, 255, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0])).is_err());
    for (packet, id, payload) in examples() {
        let mut bytes = BytesMut::from(packet.encode().unwrap().as_ref());
        assert_eq!(bytes[..2], ((payload.len() + 3) as u16).to_le_bytes());
        let raw = Frame::split(&mut bytes).unwrap().unwrap();
        assert_eq!(raw, frame(id, &payload));
        assert!(bytes.is_empty());
        assert_eq!(Packet::decode(&raw).unwrap(), packet);
        for cut in 0..payload.len() {
            assert!(
                Packet::decode(&frame(id, &payload[..cut])).is_err(),
                "id={id} cut={cut}"
            );
        }
        let mut extra = payload;
        extra.push(0);
        assert_eq!(Packet::decode(&frame(id, &extra)), Err(Error::Trailing(1)));
    }
}

#[test]
fn fragmented_and_coalesced_frames_are_consumed_exactly_once() {
    let first = Packet::Hello(GREETING.into()).encode().unwrap();
    let second = Packet::RequestPassword.encode().unwrap();
    for cut in 0..first.len() {
        let mut buf = BytesMut::from(&first[..cut]);
        assert_eq!(Frame::split(&mut buf).unwrap(), None);
        assert_eq!(buf.as_ref(), &first[..cut]);
        buf.extend_from_slice(&first[cut..]);
        buf.extend_from_slice(&second);
        assert_eq!(Frame::split(&mut buf).unwrap().unwrap().id, 1);
        assert_eq!(Frame::split(&mut buf).unwrap().unwrap().id, 37);
        assert!(buf.is_empty());
    }
    for len in 0..3 {
        assert_eq!(
            Frame::split(&mut BytesMut::from(&[len, 0][..])),
            Err(Error::Length(len.into()))
        );
    }
}

#[test]
fn codec_limits_and_noncanonical_inputs() {
    for input in [
        &[128; 5][..],
        &[255, 255, 255, 255, 8],
        &[1, 0xff],
        &[0xff, 0x7f],
        &[0x80],
    ] {
        assert!(Packet::decode(&frame(1, input)).is_err());
    }
    assert_eq!(
        Packet::decode(&frame(3, &[9, 255])).unwrap(),
        Packet::AssignSlot {
            player: 9,
            special: true
        }
    );
    assert_eq!(Packet::decode(&frame(253, &[])), Err(Error::Unknown(253)));
    let max = Packet::Hello("a".repeat(MAX_FRAME - 6)).encode().unwrap();
    assert_eq!(max.len(), MAX_FRAME);
    assert_eq!(&max[..2], &[255, 255]);
    assert!(Packet::Hello("a".repeat(MAX_FRAME - 5)).encode().is_err());
    assert!(
        Packet::Buffs {
            player: 0,
            types: vec![0]
        }
        .encode()
        .is_err()
    );
    let mut oversized = vec![3];
    oversized.extend([1, 0].repeat(MAX_BUFFS + 1));
    oversized.extend([0, 0]);
    assert!(Packet::decode(&frame(50, &oversized)).is_err());
    let max_buffs = Packet::Buffs {
        player: 3,
        types: vec![3; MAX_BUFFS],
    };
    assert_eq!(
        Packet::decode(&frame(50, &max_buffs.encode().unwrap()[3..])).unwrap(),
        max_buffs
    );
}

#[test]
fn nested_network_text_and_limits() {
    use NetworkText::*;
    let packet = Packet::Kick(Key(
        "k".into(),
        vec![Formattable("{0}".into(), vec![Literal("é".into())])],
    ));
    let payload = b"\x02\x01k\x01\x01\x03{0}\x01\0\x02\xc3\xa9";
    assert_eq!(&packet.encode().unwrap()[3..], payload);
    assert_eq!(Packet::decode(&frame(2, payload)).unwrap(), packet);
    for bad in [&[3, 0][..], &[2, 0, 1], &[0, 0, 0]] {
        assert!(Packet::decode(&frame(2, bad)).is_err());
    }
    let mut nested = [2, 0, 1].repeat(32);
    nested.extend([0, 0]);
    assert!(Packet::decode(&frame(2, &nested)).is_err());
    assert!(
        Packet::Kick(Key("k".into(), vec![Literal("".into()); 256]))
            .encode()
            .is_err()
    );
}

proptest! {
    #[test]
    fn utf8_string_lengths_count_bytes(text in ".{0,400}") {
        let packet = Packet::Hello(text);
        let wire = packet.encode().unwrap();
        prop_assert_eq!(Packet::decode(&frame(1,&wire[3..])).unwrap(),packet);
    }
    #[test]
    fn arbitrary_wire_data_is_fallible_without_panics(id: u8, payload in proptest::collection::vec(any::<u8>(), 0..1024)) {
        let _ = Packet::decode(&frame(id,&payload));
        let _ = Frame::split(&mut BytesMut::from(payload.as_slice()));
    }
}

#[test]
fn responses_recorded_from_official_1458_server() {
    let cases: &[(&[u8], Packet)] = &[
        (
            b"\x05\0\x03\0\0",
            Packet::AssignSlot {
                player: 0,
                special: false,
            },
        ),
        (b"\x03\0\x25", Packet::RequestPassword),
        (
            b"\x19\0\x02\x02\x13LegacyMultiplayer.4\0",
            Packet::Kick(NetworkText::key("LegacyMultiplayer.4")),
        ),
        (
            b"\x19\0\x02\x02\x13LegacyMultiplayer.1\0",
            Packet::Kick(NetworkText::key("LegacyMultiplayer.1")),
        ),
        (
            b"\x13\0\x02\x02\x0dNet.EmptyName\0",
            Packet::Kick(NetworkText::key("Net.EmptyName")),
        ),
    ];
    for (raw, expected) in cases {
        let f = Frame::split(&mut BytesMut::from(*raw)).unwrap().unwrap();
        assert_eq!(Packet::decode(&f).unwrap(), *expected);
        assert_eq!(expected.encode().unwrap().as_ref(), *raw);
    }
}
