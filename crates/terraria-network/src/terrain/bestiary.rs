use bytes::BytesMut;
use terraria_protocol::{BestiaryUpdate, Error, MAX_BESTIARY_KILLS, Packet};
use terraria_world::BestiaryState;

const SLIME_IDS: [(i16, &str); 3] = [(-3, "GreenSlime"), (1, "BlueSlime"), (244, "RainbowSlime")];

pub(super) fn record_kill(state: &mut BestiaryState, npc: i16) -> Option<BestiaryUpdate> {
    let (_, id) = SLIME_IDS.iter().find(|&&(net_id, _)| net_id == npc)?;
    let saved = state.kills.entry((*id).into()).or_default();
    let count = (*saved)
        .max(0)
        .saturating_add(1)
        .min(MAX_BESTIARY_KILLS as i32);
    if *saved == count {
        return None;
    }
    *saved = count;
    Some(BestiaryUpdate::Kills {
        npc,
        count: count as u32,
    })
}

pub(super) fn append_snapshot(state: &BestiaryState, out: &mut BytesMut) -> Result<(), Error> {
    for (npc, id) in SLIME_IDS {
        if let Some(&count) = state.kills.get(id) {
            let count = count.clamp(0, MAX_BESTIARY_KILLS as i32) as u32;
            out.extend_from_slice(
                &Packet::Bestiary(BestiaryUpdate::Kills { npc, count }).encode()?,
            );
        }
    }
    Ok(())
}
