//! Verify per-character quest status at entry and after a world save.
use super::{
    Result,
    peers::{join_named, observe},
};
use std::{net::SocketAddr, path::Path};
use terraria_network::write_packet;
use terraria_protocol::Packet;
use terraria_world::{AnglerState, World, WorldClock};
use tokio::net::TcpStream;

const QUEST: u8 = 8;

fn fixture() -> Result<World> {
    let world = World::parse(include_bytes!("../../../docs/fixtures/entry-326.wld").to_vec())?;
    let clock = WorldClock::from_world(world.metadata().time, &world.world_data()?);
    let angler = AnglerState {
        quest: QUEST.into(),
        completed: vec!["Angler B".into()],
    };
    Ok(world.checkpoint_with_state(
        &Default::default(),
        &Default::default(),
        &Default::default(),
        clock,
        Some(&angler),
    )?)
}

pub(super) fn prepare(directory: &Path) -> Result<()> {
    super::save_fixture(fixture()?, directory, "angler.wld")
}

async fn join(
    address: SocketAddr,
    password: Option<&str>,
    name: &str,
    completed: bool,
) -> Result<(TcpStream, u8)> {
    let mut log = Vec::new();
    let (socket, slot, _, _) = join_named(address, password, &mut log, Some(name)).await?;
    let received: Vec<_> = log
        .into_iter()
        .filter(|packet| matches!(packet, Packet::AnglerQuest { .. }))
        .collect();
    let expected = Packet::AnglerQuest {
        quest: QUEST,
        completed,
    };
    if received != [expected.clone()] {
        return Err(format!("expected {expected:?} for {name}, received {received:?}").into());
    }
    Ok((socket, slot))
}

pub(super) async fn run(address: SocketAddr, password: Option<&str>, saved: bool) -> Result<()> {
    let (mut reporter, first) = join(address, password, "Angler A", saved).await?;
    let (mut observer, _) = join(address, password, "Angler B", true).await?;
    if !saved {
        for _ in 0..2 {
            write_packet(&mut reporter, &Packet::AnglerQuestFinished).await?;
        }
        write_packet(&mut reporter, &Packet::Ping).await?;
        observe(&mut reporter, &Packet::Ping).await?;
        let (_other, _) = join(address, password, "Angler C", false).await?;
        drop(reporter);
        observe(
            &mut observer,
            &Packet::PlayerActive {
                player: first,
                active: false,
            },
        )
        .await?;
        let (_reporter, _) = join(address, password, "Angler A", true).await?;
    }
    println!("Each player received the current quest and their own completion state.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        net::TcpListener,
        sync::oneshot,
        time::{Duration, timeout},
    };

    #[tokio::test]
    async fn quest_completion_is_idempotent_and_survives_checkpoint() -> Result<()> {
        let world = fixture()?;
        let directory = tempfile::tempdir()?;
        let file = directory.path().join("angler.wld");
        world.save(&file)?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let (stop, end) = oneshot::channel();
        let server = tokio::spawn(terraria_network::serve_with_save(
            listener,
            4.try_into()?,
            String::new(),
            Some(world),
            Some(file.clone()),
            async {
                let _ = end.await;
            },
        ));
        timeout(Duration::from_secs(10), run(address, None, false)).await??;
        stop.send(()).map_err(|_| "server stopped before save")?;
        server.await??;
        let state = World::load(&file)?.join_state()?.angler;
        assert_eq!(state.quest, i32::from(QUEST));
        assert_eq!(state.completed, ["Angler B", "Angler A"]);
        Ok(())
    }
}
