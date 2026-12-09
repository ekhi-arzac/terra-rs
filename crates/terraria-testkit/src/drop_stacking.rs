//! Compare server-owned stack transfers, slot retirement and pickup.
use super::{
    Result,
    peers::{join, join_capturing, observe},
    resources::next,
};
use std::{collections::BTreeMap, net::SocketAddr, path::Path};
use terraria_network::write_packet;
use terraria_protocol::{DroppedItem, Equipment, Movement, NEW_ITEM, Packet};
use terraria_world::{Tile, World};
use tokio::net::TcpStream;

const LEFT: i16 = 1650;
const FLOOR: i16 = 222;

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let edits = (LEFT - 1..=LEFT + 24)
        .flat_map(|x| {
            (FLOOR - 2..=FLOOR).map(move |y| {
                (
                    [x, y],
                    Tile {
                        block: (y == FLOOR).then_some(1),
                        ..Tile::default()
                    },
                )
            })
        })
        .collect::<BTreeMap<_, _>>();
    Ok(world.with_edits(&edits, &BTreeMap::new())?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "stacking.wld")
}

async fn spawn(
    socket: &mut TcpStream,
    item: i16,
    stack: i16,
    offset: f32,
    reserve: bool,
) -> Result<DroppedItem> {
    let request = DroppedItem {
        slot: NEW_ITEM,
        position: [f32::from(LEFT) * 16. + offset, f32::from(FLOOR - 1) * 16.],
        velocity: [0.; 2],
        stack,
        prefix: 0,
        ownership: u8::from(reserve),
        item,
        shimmer: None,
        enemy_delay: None,
    };
    write_packet(socket, &Packet::DroppedItem(request)).await?;
    loop {
        if let Packet::DroppedItem(entry) = next(socket, 21).await?
            && (entry.item, entry.stack, entry.position) == (item, stack, request.position)
        {
            return Ok(entry);
        }
    }
}

async fn stack_update(socket: &mut TcpStream, slot: i16, stack: i16) -> Result<DroppedItem> {
    loop {
        if let Packet::DroppedItem(item) = next(socket, 21).await?
            && item.slot == slot
            && item.stack == stack
        {
            return Ok(item);
        }
    }
}

fn check_position(item: DroppedItem, expected_x: f32) -> Result<()> {
    if (item.position[0] - expected_x).abs() > 0.01
        || item.position[1] != f32::from(FLOOR - 1) * 16.
    {
        return Err(format!("unexpected merged position {item:?}, expected X {expected_x}").into());
    }
    Ok(())
}

pub(super) async fn run(address: SocketAddr, password: Option<&str>) -> Result<()> {
    let (mut actor, first, _, _) = join(address, password).await?;
    let (mut observer, second, _, _) = join(address, password).await?;
    let lower = spawn(&mut actor, 9, 3, 0., false).await?;
    let upper = spawn(&mut actor, 9, 9, 30., false).await?;
    for socket in [&mut actor, &mut observer] {
        let merged = stack_update(socket, lower.slot, 12).await?;
        check_position(merged, lower.position[0] + 22.5)?;
        observe(socket, &Packet::RemoveItem(upper.slot)).await?;
    }

    let almost_full = spawn(&mut actor, 3, 9996, 96., false).await?;
    let surplus = spawn(&mut actor, 3, 12, 120., false).await?;
    let capped = stack_update(&mut observer, almost_full.slot, 9999).await?;
    check_position(capped, almost_full.position[0] + 72. / 9999.)?;
    let remainder = stack_update(&mut observer, surplus.slot, 9).await?;
    check_position(remainder, surplus.position[0])?;

    let distant = spawn(&mut actor, 11, 1, 192., false).await?;
    let apart = spawn(&mut actor, 11, 2, 223., false).await?;
    let reserved = spawn(&mut actor, 2, 3, 288., true).await?;
    let other_reserved = spawn(&mut observer, 2, 5, 312., true).await?;
    let mut snapshot = Vec::new();
    let (mut late, _, _, _) = join_capturing(address, password, &mut snapshot).await?;
    for (slot, count) in [
        (lower.slot, 12),
        (capped.slot, 9999),
        (remainder.slot, 9),
        (distant.slot, 1),
        (apart.slot, 2),
        (reserved.slot, 3),
        (other_reserved.slot, 5),
    ] {
        if !snapshot.iter().any(|packet| matches!(packet, Packet::DroppedItem(drop) if drop.slot == slot && drop.stack == count)) {
            return Err(format!("late entrant missed item slot {slot} with stack {count}").into());
        }
    }
    for (slot, player) in [(reserved.slot, first), (other_reserved.slot, second)] {
        if !snapshot.iter().any(|packet| matches!(packet, Packet::ItemOwner(owner) if owner.slot == slot && owner.player == player)) {
            return Err(format!("late entrant missed reservation on slot {slot}").into());
        }
    }

    write_packet(
        &mut actor,
        &Packet::Movement(Movement {
            player: first,
            flags: [64, 16, 0, 0],
            selected: 0,
            position: lower.position,
            velocity: None,
            mount: None,
            return_points: None,
            camera: None,
        }),
    )
    .await?;
    loop {
        if let Packet::ItemOwner(owner) = next(&mut actor, 22).await?
            && owner.slot == lower.slot
            && owner.player == first
        {
            break;
        }
    }
    write_packet(&mut actor, &Packet::RemoveItem(lower.slot)).await?;
    observe(&mut late, &Packet::RemoveItem(lower.slot)).await?;
    println!(
        "Verified weighted stack transfer, stack limits, separate reservations and pickup of a merged drop."
    );
    Ok(())
}

pub(super) async fn pickup_capacity(address: SocketAddr, password: Option<&str>) -> Result<()> {
    let (mut closest, close_slot, _, _) = join(address, password).await?;
    let (mut further, far_slot, _, _) = join(address, password).await?;
    for (peer, player, offset) in [
        (&mut closest, close_slot, 24.),
        (&mut further, far_slot, 120.),
    ] {
        write_packet(
            peer,
            &Packet::Movement(Movement {
                player,
                flags: [0; 4],
                selected: 0,
                position: [f32::from(LEFT) * 16. + offset, f32::from(FLOOR - 2) * 16.],
                velocity: None,
                mount: None,
                return_points: None,
                camera: None,
            }),
        )
        .await?;
        write_packet(peer, &Packet::Ping).await?;
        observe(peer, &Packet::Ping).await?;
    }

    let equipment = |slot, item, stack| {
        Packet::Equipment(Equipment {
            player: close_slot,
            slot,
            item,
            stack,
            prefix: 0,
            flags: 0,
        })
    };
    for slot in 0..50 {
        write_packet(&mut closest, &equipment(slot, 2, 9999)).await?;
    }
    let drop = spawn(&mut closest, 3, 5, 0., false).await?;
    tokio::try_join!(
        expect_owner(&mut closest, drop.slot, far_slot),
        expect_owner(&mut further, drop.slot, far_slot),
    )?;
    write_packet(&mut further, &Packet::RemoveItem(drop.slot)).await?;
    observe(&mut closest, &Packet::RemoveItem(drop.slot)).await?;

    for (stack, expected) in [(9998, close_slot), (9999, far_slot)] {
        write_packet(&mut closest, &equipment(10, 3, stack)).await?;
        let drop = spawn(&mut closest, 3, 5, 0., false).await?;
        tokio::try_join!(
            expect_owner(&mut closest, drop.slot, expected),
            expect_owner(&mut further, drop.slot, expected),
        )?;
        let (owner, observer) = if expected == close_slot {
            (&mut closest, &mut further)
        } else {
            (&mut further, &mut closest)
        };
        write_packet(owner, &Packet::RemoveItem(drop.slot)).await?;
        observe(observer, &Packet::RemoveItem(drop.slot)).await?;
    }
    println!("Both players saw the farther reservation when the nearby inventory was full.");
    println!("One remaining space in a matching stack made the nearer player eligible again.");
    Ok(())
}

async fn expect_owner(socket: &mut TcpStream, slot: i16, expected: u8) -> Result<()> {
    loop {
        if let Packet::ItemOwner(owner) = next(socket, 22).await?
            && owner.slot == slot
            && owner.player != 255
        {
            if owner.player != expected {
                return Err(format!(
                    "drop {slot} reserved for {}, expected {expected}",
                    owner.player
                )
                .into());
            }
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::{net::TcpListener, sync::oneshot, time::timeout};

    #[tokio::test]
    async fn merged_stacks_can_be_seen_and_picked_up_across_clients() -> Result<()> {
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
        timeout(Duration::from_secs(8), run(address, None)).await??;
        stop.send(())
            .map_err(|_| "server stopped before shutdown")?;
        server.await??;
        Ok(())
    }

    #[tokio::test]
    async fn reservations_account_for_regular_inventory_capacity() -> Result<()> {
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
        timeout(Duration::from_secs(8), pickup_capacity(address, None)).await??;
        stop.send(())
            .map_err(|_| "server stopped before shutdown")?;
        server.await??;
        Ok(())
    }
}
