//! Exercise one-to-one ore transfers, immersion depth, and pickup reacquisition.
use super::{
    Result,
    drop_motion::spawn_item,
    peers::{join, join_capturing, observe},
    resources::next,
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};
use terraria_network::write_packet;
use terraria_protocol::{DroppedItem, Movement, NEW_ITEM, Packet};
use terraria_world::{Liquid, Tile, World};
use tokio::net::TcpStream;

const FLOOR: i16 = 230;
const LEFT: i16 = 1650;
const SHALLOW: i16 = 1720;
const ORES: [(i16, i16); 15] = [
    (947, 1106),
    (1106, 366),
    (366, 1105),
    (1105, 365),
    (365, 1104),
    (1104, 364),
    (364, 702),
    (702, 13),
    (13, 701),
    (701, 14),
    (14, 700),
    (700, 11),
    (11, 699),
    (699, 12),
    (12, 133),
];

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let mut edits = BTreeMap::new();
    for (column, depth) in (0..ORES.len() as i16)
        .map(|index| (LEFT + 4 * index, 3))
        .chain([(SHALLOW, 1)])
    {
        for x in column - 1..=column + 1 {
            for y in FLOOR - 7..=FLOOR {
                let wall = x != column || y == FLOOR;
                edits.insert(
                    [x, y],
                    Tile {
                        block: wall.then_some(1),
                        liquid: (!wall && y >= FLOOR - depth).then_some((Liquid::Shimmer, 255)),
                        ..Tile::default()
                    },
                );
            }
        }
    }
    Ok(world.with_edits(&edits, &BTreeMap::new())?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "shimmer.wld")
}

async fn spawn(owner: &mut TcpStream, item: i16, column: i16, row: i16) -> Result<DroppedItem> {
    spawn_item(
        owner,
        DroppedItem {
            slot: NEW_ITEM,
            item,
            stack: 7,
            prefix: 0,
            ownership: 0,
            position: [column, row].map(|tile| f32::from(tile) * 16.),
            velocity: [0.; 2],
            shimmer: None,
            enemy_delay: None,
        },
    )
    .await
}

pub(super) async fn run(address: SocketAddr, password: Option<&str>) -> Result<()> {
    let (mut owner, player, _, _) = join(address, password).await?;
    let (mut observer, _, _, _) = join(address, password).await?;
    let shallow = spawn(&mut owner, 12, SHALLOW, FLOOR - 1).await?;
    let mut outputs = BTreeMap::new();
    for (index, (input, output)) in ORES.into_iter().enumerate() {
        let drop = spawn(&mut owner, input, LEFT + 4 * index as i16, FLOOR - 2).await?;
        outputs.insert(drop.slot, (drop, output));
    }
    let mut remaining = outputs.clone();
    while !remaining.is_empty() {
        let Packet::DroppedItem(item) = next(&mut observer, 21).await? else {
            continue;
        };
        if !matches!(item.shimmer, Some((true, _))) {
            continue;
        }
        if let Some((source, output)) = remaining.remove(&item.slot)
            && (item.item, item.stack, item.shimmer) != (output, source.stack, Some((true, 1.)))
        {
            return Err(
                format!("wrong shimmer transformation for {}: {item:?}", source.item).into(),
            );
        }
    }
    let mut snapshot = Vec::new();
    let (mut late, _, _, _) = join_capturing(address, password, &mut snapshot).await?;
    for (&slot, &(source, output)) in &outputs {
        if !snapshot.iter().any(|packet| matches!(packet,
            Packet::DroppedItem(item) if item.slot == slot && item.item == output
                    && item.stack == source.stack && item.shimmer.is_some_and(|(converted, time)| converted && time > 0.)))
        {
            return Err(format!("late entrant missed transformed slot {slot}").into());
        }
    }
    if !snapshot
        .iter()
        .any(|packet| matches!(packet, Packet::DroppedItem(item) if *item == shallow))
    {
        return Err("the shallow pool changed the copper stack".into());
    }

    let (&slot, &(source, _)) = outputs
        .first_key_value()
        .ok_or("missing transformed ores")?;
    write_packet(
        &mut owner,
        &Packet::Movement(Movement {
            player,
            flags: [64, 16, 0, 0],
            selected: 0,
            position: source.position,
            velocity: None,
            mount: None,
            return_points: None,
            camera: None,
        }),
    )
    .await?;
    // A client cannot remove the still-unowned stack during its conversion cooldown.
    let remove = Packet::RemoveItem(slot);
    write_packet(&mut owner, &remove).await?;
    let settled = loop {
        if let Packet::ItemOwner(owner) = next(&mut owner, 22).await?
            && owner.slot == slot
            && owner.player == player
        {
            break owner.position;
        }
    };
    if settled[1] >= f32::from(FLOOR - 3) * 16. {
        return Err(
            format!("transformed drop did not rise to the pool surface: {settled:?}").into(),
        );
    }
    write_packet(&mut owner, &remove).await?;
    observe(&mut late, &remove).await?;
    println!(
        "Verified all 15 ore transformations, shallow-pool protection, late entry and pickup after rising."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::{net::TcpListener, sync::oneshot, time::timeout};

    #[tokio::test]
    async fn players_share_converted_ore_and_pickup_after_rising() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let (stop, closed) = oneshot::channel();
        let server = tokio::spawn(terraria_network::serve(
            listener,
            3.try_into()?,
            String::new(),
            Some(fixture()?),
            async {
                let _ = closed.await;
            },
        ));
        timeout(Duration::from_secs(10), run(address, None)).await??;
        stop.send(())
            .map_err(|_| "server stopped before shutdown")?;
        server.await??;
        Ok(())
    }
}
