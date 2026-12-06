//! Compare the stock client's contact-hurt, health and death messages on a slime fixture.
use super::{
    Result, npc_combat,
    peers::{join_capturing, observe},
};
use std::{net::SocketAddr, time::Duration};
use terraria_network::{read_frame, write_packet};
use terraria_protocol::{
    DeathReason, Movement, NetworkText, Packet, PlayerDeath, PlayerHurt, Spawn, Vitals,
};
use tokio::{io::AsyncWriteExt, net::TcpStream};

async fn join_at_health(
    addr: SocketAddr,
    password: Option<&str>,
    expected: Vitals,
    dead: bool,
) -> Result<TcpStream> {
    let mut log = Vec::new();
    let (socket, _, _, _) = join_capturing(addr, password, &mut log).await?;
    let health = log.iter().rev().find_map(|packet| match packet {
        Packet::Life(life) if life.player == expected.player => Some(*life),
        _ => None,
    });
    let marked_dead = log.contains(&Packet::SetDeadAppearance(expected.player));
    if health != Some(expected) || marked_dead != dead {
        return Err(format!(
            "expected {expected:?} (dead {dead}), saw {health:?} (dead {marked_dead})"
        )
        .into());
    }
    Ok(socket)
}

async fn see_death(socket: &mut TcpStream, victim: u8, world: &str) -> Result<()> {
    loop {
        let frame = read_frame(socket)
            .await?
            .ok_or("EOF watching slime death")?;
        if frame.id == 2 {
            return Err("server disconnected a slime death observer".into());
        }
        if frame.id != 82 || !frame.payload.starts_with(&[1, 0]) {
            continue;
        }
        let packet = Packet::decode(&frame)?;
        let Packet::ChatMessage {
            author: 255,
            text,
            color: [225, 25, 25],
        } = &packet
        else {
            continue;
        };
        if let NetworkText::Key(key, args) = text
            && key == "DeathSource.NPC"
            && matches!(args.as_slice(), [NetworkText::Key(base, names), NetworkText::Key(npc, _)]
                if base.starts_with("DeathTextGeneric.") && npc == "NPCName.BlueSlime"
                && names == &[NetworkText::Literal(format!("Probe{victim}")), NetworkText::Literal(world.to_owned())])
        {
            println!("  Observed NPC death localization {key}, {args:?}");
            return Ok(());
        }
        return Err(format!("unexpected slime death announcement {packet:?}").into());
    }
}

pub(super) async fn run(addr: SocketAddr, password: Option<&str>) -> Result<()> {
    let mut initial = Vec::new();
    let (mut player, slot) = npc_combat::join(addr, password, &mut initial).await?;
    let slime = npc_combat::last_npc(&initial, 1).ok_or("missing Blue Slime in contact fixture")?;
    let world = initial
        .iter()
        .find_map(|packet| match packet {
            Packet::WorldData(info) => Some(info.name.as_str()),
            _ => None,
        })
        .ok_or("missing contact fixture name")?;
    let (mut observer, _) = npc_combat::join(addr, password, &mut Vec::new()).await?;
    let movement = Packet::Movement(Movement {
        player: slot,
        flags: [64, 16, 0, 0],
        selected: 0,
        position: [slime.position[0] - 12., slime.position[1] - 24.],
        velocity: None,
        mount: None,
        return_points: None,
        camera: None,
    });
    write_packet(&mut player, &movement).await?;
    observe(&mut observer, &movement).await?;
    tokio::time::sleep(Duration::from_millis(1200)).await;

    let reason = DeathReason {
        npc: Some(i16::from(slime.slot)),
        ..Default::default()
    };
    let hit = Packet::PlayerHurt(PlayerHurt {
        player: slot,
        reason: reason.clone(),
        damage: 7,
        direction: -1,
        critical: false,
        pvp: false,
        dodgeable: true,
        immunity_slot: -1,
    });
    let mut life = Vitals {
        player: slot,
        current: 100,
        maximum: 100,
    };
    let before = Packet::Life(life);
    let hit_frame = hit.encode()?;
    // The local client uploads its pre-hit life before packet 117.
    player
        .write_all(
            &[
                before.encode()?.as_ref(),
                hit_frame.as_ref(),
                hit_frame.as_ref(),
            ]
            .concat(),
        )
        .await?;
    observe(&mut observer, &before).await?;
    observe(&mut observer, &hit).await?;
    observe(&mut observer, &hit).await?;
    life.current = 86;
    let mut late = join_at_health(addr, password, life, false).await?;

    // The next actual vitals upload supersedes the interim health.
    life.current = 96;
    write_packet(&mut player, &Packet::Life(life)).await?;
    observe(&mut late, &Packet::Life(life)).await?;
    drop(late);

    life.current = 5;
    write_packet(&mut player, &Packet::Life(life)).await?;
    write_packet(&mut player, &hit).await?;
    observe(&mut observer, &hit).await?;
    life.current = 0;
    drop(join_at_health(addr, password, life, true).await?);
    let death = Packet::PlayerDeath(PlayerDeath {
        player: slot,
        reason,
        damage: 7,
        direction: -1,
        pvp: false,
    });
    write_packet(&mut player, &death).await?;
    see_death(&mut player, slot, world).await?;
    see_death(&mut observer, slot, world).await?;
    observe(&mut observer, &death).await?;
    drop(join_at_health(addr, password, life, true).await?);
    let spawn = Packet::Spawn(Spawn {
        player: slot,
        point: [-1, -1],
        respawn_timer: 0,
        deaths: [1, 0],
        team: 0,
        context: 0,
    });
    write_packet(&mut player, &spawn).await?;
    observe(&mut observer, &spawn).await?;
    life.current = 100;
    let _late = join_at_health(addr, password, life, false).await?;
    println!(
        "Verified NPC contact reports, interim health, vitals reconciliation, attributed death and respawn."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{net::TcpListener, sync::oneshot, time::timeout};

    #[tokio::test]
    async fn players_share_slime_contact_health_and_death() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let (stop, closed) = oneshot::channel();
        let server = tokio::spawn(terraria_network::serve(
            listener,
            5.try_into()?,
            String::new(),
            Some(npc_combat::fixture()?),
            async {
                let _ = closed.await;
            },
        ));
        timeout(Duration::from_secs(8), run(addr, None)).await??;
        stop.send(()).map_err(|_| "contact server stopped")?;
        server.await??;
        Ok(())
    }
}
