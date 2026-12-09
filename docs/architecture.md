# Architecture and reference analysis

## Reference identity

The supplied `Linux/TerrariaServer.exe` is a managed PE assembly named `TerrariaServer`, version **1.4.5.8**. Its SHA-256 is `4b87890ac53d40f61db5f928693a379acf4ccbd8ed3b47eb32fb096f145df034`. The PE version strings, server banner and first entry in `Linux/changelog.txt` agree. `MessageBuffer.GetData` and `NetMessage.SendData` both use release number **326** for the greeting. Independently, `WorldFile.SaveFileFormatHeader` writes **326** as the world version.

The distribution includes a Bash wrapper, an x86-64 MonoKickstart launcher, managed framework and FNA libraries, native SDL3, FNA3D and FAudio libraries, runtime configuration, an icon and a changelog. The original checkout contained a Cargo starter and the project brief. It supplied no decompiled C#, gameplay client, world, packet capture or dedicated server configuration.

Read the IL directly using Python analysis dependencies in a disposable virtual environment. These commands show the method bodies, field references, literal values, overload signatures and switch targets from this exact assembly. Redirect output locally when inspecting the large dispatch methods.

```sh
python3 -m venv /tmp/terraria-il
/tmp/terraria-il/bin/pip install dnfile==0.18.0 dncil==1.0.2
/tmp/terraria-il/bin/python tools/inspect_il.py Linux/TerrariaServer.exe \
    Terraria.MessageBuffer::GetData Terraria.NetMessage::SendData > /tmp/dispatch.il
/tmp/terraria-il/bin/python tools/inspect_il.py Linux/TerrariaServer.exe \
    Terraria.IO.WorldFile::SaveWorld_Version2 Terraria.IO.WorldFile::LoadFileFormatHeader
```

A type name alone lists its fields and methods. In the dispatch methods the first switch indexes `message ID - 1`. Tool offsets are decimal positions in the method body, including the method header. RVAs identify the body within this assembly. Keep binary distributions and IL listings outside commits.

## Rust ownership

| Component | Responsibility |
| --- | --- |
| terraria-binary | Bounds-checked .NET primitives shared by file and wire readers. |
| terraria-world | Validated immutable world image, column index, world-data projection, row-major tile sections, container and tile entity records, and lossless save. |
| terraria-protocol | Version-specific typed packets, fallible field codecs and immutable Bytes frames. It has no sockets or global game state. |
| terraria-network | Tokio listener, bounded admission, socket I/O, connection phases, terrain streaming and the active player roster. |
| terraria-server | TOML configuration, structured logging, startup and shutdown. |
| terraria-testkit | Headless TCP client and semantic comparison of two live servers. |

The listener alone owns the free slots. Each admitted socket gets one task and one staging character. A JoinSet returns slots to the listener on completion. A full listener sends the vanilla full-server kick with a bounded write deadline. Reads and writes run in order with TCP backpressure. No unbounded application queue is needed during the handshake. A 90-second absolute join deadline also covers partial reads and blocked writes. Shutdown stops admission, closes sockets and drains the roster owner. The immutable world is shared by all peers. At most four blocking workers build and compress sections. Each transfer writes one section followed by its batched chest contents. The active roster owns the set of sections scheduled for each connection.

The active roster has one owner and a bounded 256-event input channel. Its per-peer output queues have 64 entries. A slow consumer is disconnected. Each active connection reads frames and drains its outgoing queue independently, retaining partial TCP reads when a peer broadcasts. The leave event is queued before the listener releases the slot.

## Reference entry points

| System | Entry points and observed ownership |
| --- | --- |
| Connections | `Netplay.OnConnectionAccepted` and `FindNextOpenClientSlot` own slot allocation. `RemoteClient` owns a socket, state, termination flags, timeout and sent-section tracking. `NetMessage.CheckBytes` splits the receive buffer and dispatches complete frames. |
| Messages | `ID.MessageID` names the IDs. `MessageBuffer.GetData` (RVA 0x14d2e4) handles mode and phase checks, field decoding and effects. `NetMessage.SendData` (0x167c7c) writes the matching fields and dispatches to the intended recipients. |
| Player and inventory | Clients upload join-time appearance, vitals, loadout, buffs and equipment. The receiving server selects the player by connection. `PlayerItemSlotID..cctor` allocates the 990 serialized slot indices. `Item.SetDefaults` and the slot reference type link inventory entries to game definitions. A successful spawn transfers the staged character into the roster. Active changes use the socket-assigned slot. |
| World files and generation | `IO.WorldFile.LoadWorld` selects a versioned reader. `LoadWorld_Version2` uses a directory, frame-importance table and section loaders. `SaveWorld_Version2` writes the sections and backpatches their end offsets. `WorldGen` owns generation and terrain updates. `Tile` holds active type, wall, liquid, frames and packed flags. |
| World transmission | Request 6 transitions vanilla state 1 to 2 and triggers WorldData (7). `NetMessage.SendSection` and `RemoteClient.TileSections` track delivery. `Netplay.GetSectionX/Y` divides tile coordinates by 200 and 150 respectively. `CompressTileBlock` writes x/y as i32 and width/height as i16 inside a DeflateStream, then delegates tile and entity encoding to `CompressTileBlock_Inner`. |
| Tick and entities | `Main.DedServ` drives a 1000/60 ms accumulator. With no fully joined player it services networking. With joined players it calls the game update. In `DoUpdateInWorld_Inner` the observed relative order is players, NPC spawning, pressure plates, NPCs, projectiles, items, time, world generation/invasion and server/client updates. Other passes occur between these calls. `Player`, `NPC`, `Projectile` and `Item` state is reached through the world update routines. |
| Shutdown | `Main.DedServ` handles console input and server-loop termination. `WorldFile.InternalSaveWorld` and `DoRollingBackups` are the reference save/backup entry points. |

The roster owns the 60 Hz simulation timer. The first active player starts it and the last departure pauses it. Joining players receive the live clock with each initial world-data response. A transition during section transfer is replayed through the same revision check as terrain changes. The disk worker snapshots calendar and edit state under one read lock. Player, NPC and item simulation can use the same owner in reference tick order.

The same tick decrements the saved rain timer at the active day rate. Expiration clears the live intensity and sends world data with the phase time before that tick's clock increment. Player entry, surface spawning and tree growth read the live rain state. Checkpoints retain the remaining timer and intensity.

At dawn the roster selects one eligible Angler quest and clears the previous day's completion list in the same revision. Eligibility follows the installed server's Hardmode, defeated-boss, world evil and surface rules. The two fields are read together for entry and checkpoints.

The roster serializes world-item allocation, pickup reservations, chest access and resource edits. Ground items occupy 400 slots and use owner updates for position and velocity. The server checks pickup candidates every 100 ms and requests a release from the previous owner before transferring a live reservation. For common materials, the candidate snapshot includes open inventory slots and partially filled matching stacks. Specialized pickup ranges, Void Vault pickup and capacity rules for other items remain incomplete.

Crafting from nearby chests uses the same roster and chest journal. The server checks eligibility by section, distance, lock and current opener. It stages each requested item or recipe group against the remaining stacks in request order. All staged deductions commit together if the request can be filled, then chest-slot updates precede the crafting result.

A sparse map holds the latest tile and chest slot changes. A new movement section prompts the roster to queue missing sections in the player’s immediate neighborhood. Automatic and explicit requests snapshot tile, chest and sign changes before queuing the transfer. The socket uses the same FIFO for snapshots and subsequent patches, and compression stays on the terrain workers. Terrain patches go to clients whose queues include the section. A revision taken before the initial transfer lets joining sockets catch up with changes before packet 129. One blocking worker writes each requested checkpoint using the changes since its last successful publication. It copies edits and their revision under the read lock, releases the lock before doing file I/O, and preserves later edits for the next save. It compares the previous image against disk before rotating backups and atomically replacing the world. The listener drains the roster on shutdown before requesting the final checkpoint.

Supported town residents keep their saved NPC slot, position, name and variation. At load, clearly exposed homes are reported as homeless after checking both axes at the saved home and the nearby fallback starts. The terrain sender includes local residents by section and the full list at world entry. The roster answers name requests using the same resident slots.

Client housing requests validate a bounded room and choose a standing tile. The terrain owner checks tracked rooms touched by tile edits under the same lock as the edit. The roster sends each changed home to connected players and reads current homes during entry. Checkpoints write the NPC home fields and room-manager assignment alongside any terrain changes that affected the home.

World loading indexes the lower tile of forest saplings during the column scan. Terrain edits keep that index current. The roster samples eligible surface cells and checks saplings overlapping active fertilizer. A growth attempt checks both sapling tiles, support and clearance before publishing the trunk as one terrain edit. Saves retain the result through ordinary tile runs.

The same column scan indexes the edges of saved liquid runs. A terrain edit queues the tile and its cardinal neighbors for flow. Each simulation tick examines at most 192 queued cells and saved edges, with recent edits ahead of the remaining startup scan. Each kind falls into available capacity and equalizes across adjoining open cells when supported. Lava and honey transfers use six- and eleven-tick intervals respectively while the flow queue is active. Each step commits the final amounts and blocks formed from downward contact in one terrain revision, then publishes section-scoped updates.

The switch pulse collects complete inlet and outlet pump footprints separately for each wire color. It transfers liquid into available capacity and stages the source and outlet cells in the same revision as the switch frame and actuator changes. The roster publishes section-scoped liquid batches and the terrain journal carries the resulting amounts through late joins and saves. Flow can enter and leave pump tiles.

Team membership and PvP status belong to the active connection. The roster initializes team from the stock spawn message, includes both values in join snapshots and decides party-chat recipients when it processes the command.

A death report updates the roster's life and PvP death state and releases the player's open chest. A later spawn replaces the prior position, team and spawn record. The local client detects enemy contact. Its pre-hit vitals and hurt report let the roster update the snapshot while waiting for the next vitals upload. Cross-player PvP reports also update snapshot health for supported targets. The roster advances the spawn and hit immunity timers on its simulation tick. Health uploads, item reservation selection, door obstruction checks and joining snapshots read the same player state.

The roster owns mutable health and motion for supported enemies loaded from the save. Hits use the reported damage with the enemy's defense and critical multiplier. Each tick sweeps the enemy's collision box against the tile cache. Grounded enemies at rest recheck their support when terrain edits change the content revision. Movement updates reach active players in batches. Late entry uses current position, velocity and health and clears enemies defeated during the transfer. Checkpoints store changed positions and remove defeated records by original file slot. Town records and untouched non-town records stay in the file.

A defeat places Gel and any Rainbow Bricks in the existing ground item roster. Drops start near the center of the defeated enemy and use the same motion and nearest-player pickup rules as other drops. Loot quantity and starting velocity use the world ID to seed the session's random generator. A player can persist material by depositing it in a chest.

Supported slime defeats update the world's banner tally in the same revision as removal of a saved enemy. The roster broadcasts tally and availability changes and sends each claim result to the requesting socket. World entry takes a fresh banner snapshot and catches up if the revision changes during transfer. The disk worker stores both arrays in the world header with the other edits in the checkpoint.

The same defeat revision includes the bestiary kill count. The world file stores counts by persistent string ID, and the roster sends updates by network NPC ID. Late entrants receive current counts for supported slimes. The disk worker rewrites the bestiary section on a bestiary edit and retains other kill records, sightings and conversations.

The same roster spawns Blue and Green Slimes above exposed grass during ordinary Classic daytime before Hardmode. Spawn attempts sample a bounded area around a living player and reject sites in any connected player's viewing rectangle. The roster reserves saved NPC slots, increments the generation on each natural slot reuse, and expires natural enemies after 750 ticks outside the active-player range. Natural enemies stay in memory for the session.

Naturally spawned slimes wait on solid ground between two short hops and a higher hop. They start in the direction of their spawn target. A wounded slime checks for the nearest living player before each launch. The roster applies the hop through the same collision sweep as knockback and publishes the jump phase, position and velocity in NPC snapshots.

The roster tracks supported projectiles by owner and local slot, with a global cap of 1,000. It checks the key against the sending connection and clears the owner’s entries on departure. The connection requests a snapshot of grappling hooks and fishing bobbers after sending terrain. On activation, the roster sends removals for entries that disappeared or changed generation since that first snapshot, then sends the current active projectiles. The same roster owner processes subsequent updates in order.

A world-clock tick updates the save revision. Tile and container mutations also record a content revision, allowing saves and joins to skip the terrain and container journals when only time has advanced. A clock-only checkpoint copies the original sections and validates the new world image before publishing.

The roster also steps active drops at 60 Hz. Each step transfers compatible unreserved stacks before advancing motion. A spatial lookup finds nearby sources, and ascending slot order makes transfers deterministic. Removing an emptied source uses the existing slot reuse delay. One tile cache serves all motion in a step. The collision sweep checks loaded tile shapes against a 16-pixel box. Flat conveyor tops accelerate drops horizontally according to the width of contact, including on half-blocks. Liquid contact uses a smaller central box and the loaded liquid depth. The last immersion state supplies drag and gravity for the next step. A settled drop rechecks its support when the world content revision changes, including when a tile is hammered. Lava destruction and Shimmer timers also run for stationary drops. Only unreserved ores convert on the server. They rise and become eligible for a new pickup reservation after cooldown. Ownership selection and join snapshots use the current simulated position. Ground item slots remain session state.

The roster owns sign placement, opening, edits and removal. A section snapshots sign text under the same lock as its terrain. Initial catch-up sends removals before the corresponding terrain patches, followed by current text. The disk worker includes positional sign edits in the same validated checkpoint as the calendar, terrain and containers.

The roster resolves each switch press from one view of the terrain. The traversal follows connected cells by color, deduplicates loops and computes the final block states before committing them together. The visit limit bounds the work for one press. The roster groups resulting patches by section for peers already in the world.
