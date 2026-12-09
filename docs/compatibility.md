# Compatibility evidence

## Tested on Linux x86-64

The supplied Terraria 1.4.5.8 Linux server generated a fresh small classic world. A Rust headless client sent the same direct-TCP scenarios to that server and to the Rust listener. The pairs were idle at the start of each scenario. Each comparison used decoded message order, slot, flag and localized kick reason, with no normalization.

| Server configuration | Scenario | Matching responses |
| --- | --- | --- |
| Open | Join | 3 (slot 0, false) |
| Classic world | Journey character | 3, 2 (key Net.PlayerIsCreativeAndWorldIsNotCreative) |
| Open | Wrong version | 2 (key LegacyMultiplayer.4) |
| Open | Character upload followed by empty name | 3, 2 (key Net.EmptyName) |
| Password | Wrong password | 37, 2 (key LegacyMultiplayer.1) |
| Password | Correct password | 37, 3 |
| Password | Character upload followed by empty name | 37, 3, 2 (key Net.EmptyName) |

The upload probe sends a named character, UUID, life, mana, buffs, loadout and an equipment slot before requesting a deterministic rejection with a second appearance. The observed response establishes progress through this sequence. It does not establish equality of hidden character state. Byte fixtures in the codec tests cover the wire layouts. The slot assignment, challenge and localization keys above also have live server evidence.

## Reproduce a comparison

Launch the supplied official server with a disposable world, direct IP bound to loopback and UPnP disabled. Its wrapper and native launcher need execute permission on Linux. A minimal official config for an isolated run follows. Give the world an explicit writable path.

```ini
world=/tmp/terraria-oracle/Oracle.wld
worldname=Oracle
autocreate=1
seed=12345
port=18777
maxplayers=8
upnp=0
```

```sh
mkdir -p /tmp/terraria-oracle
bash Linux/TerrariaServer -config /absolute/path/oracle.conf -ip 127.0.0.1 -noupnp -savedirectory /tmp/terraria-oracle
```

Start the Rust listener in a second terminal. Use idle servers so the first free player index is reproducible.

```sh
cargo run -p terraria-server -- --config server.example.toml
cargo run -p terraria-testkit -- compare 127.0.0.1:18777 127.0.0.1:7777 join
cargo run -p terraria-testkit -- compare 127.0.0.1:18777 127.0.0.1:7777 wrong-version
cargo run -p terraria-testkit -- compare 127.0.0.1:18777 127.0.0.1:7777 upload
```

Use `journey-on-classic` to exercise the 1.4.5.8 character/world mode rejection. For protected runs, set matching nonempty passwords on both servers and set `TERRARIA_PROBE_PASSWORD` in the probe environment. The `wrong-password` scenario sends an intentional mismatch. The tool prints received payloads and semantic responses, reports the first differing response index, and exits unsuccessfully on a mismatch, unexpected outcome or timeout.

## Current boundary

Verification uses headless TCP clients and the supplied 1.4.5.8 dedicated server. The user also confirmed that the installed stock 1.4.5.8 client stayed connected to tesst. After spawn the client sent creative powers module 6, a seven-byte biome report and an empty latency ping. NPC and event synchronization, full simulation and combat are pending. Server-side character mode, social transports and duplicate-name checks remain outside the implemented join behavior. The Rust server has been built and exercised on Linux x86-64. The workspace, including tests and benchmarks, passed `cargo check` for Windows x86-64 GNU and macOS ARM64. Linking and runtime tests on those operating systems are pending.

## World-file verification

The oracle-generated small classic world had seed 12345, dimensions 4200 × 1200, spawn (2095, 232), 176 chests and no signs. Rust walked all 5,040,000 tile positions via complete column runs and saved a 2,995,402-byte copy. Both files had SHA-256 `498d48e66d1908686b136c628a56b60c3902be44efe979445a97b41bcdca6aa7`. The official server loaded the Rust copy and accepted a headless handshake. Newly generated worlds can differ in identifiers and timestamps.

The [173-byte WorldData fixture](fixtures/world-info-326.bin) came from that reloaded world. Its frame starts with `ad 00 07`. The decoded prefix gives time 13500, width 4200, height 1200, spawn (2095, 232), world ID 1904902962 and name Oracle. Its SHA-256 is `a31031c608a27622e70d37d62952711aaeb6e9f4b00838900f9c8c8df64b4c71`. Reproduce a capture by sending a character upload and request 6 to the official server. The codec decodes and re-encodes this fixture byte for byte.

```sh
cargo run -p terraria-testkit -- capture-world 127.0.0.1:18777 world-info.bin
```

## Initial benchmarks

```sh
cargo bench --bench packets
TERRARIA_BENCH_WORLD=/path/to/world.wld cargo bench --bench world
```

One release-profile run on the world above measured 72.9 ns per equipment encode/frame/decode, 12.8 ms to read and index the file, 1.15 µs per indexed tile lookup, and 1.75 ms for a verified copy under /tmp. These single-machine timings depend on filesystem, cache and hardware.

## Headless world entry and multiplayer

Start the official server on a local port, load an existing world and issue its console `save` while idle. Point the native listener at that same saved image. Use separate save directories when running multiple official instances.

```sh
cargo run -p terraria-testkit -- compare 127.0.0.1:18777 127.0.0.1:7777 enter
cargo run -p terraria-testkit -- compare 127.0.0.1:18777 127.0.0.1:7777 enter-personal
cargo run -p terraria-testkit -- peers 127.0.0.1:18777 127.0.0.1:7777
```

| World and request | Ordered responses compared | Terrain and inventory verified through spawn |
| --- | ---: | --- |
| Small classic, seed 12345, world spawn | 393 | 15 sections, 450,000 tiles, 9 chests, 360 slots |
| Small expert, seed 67890, world and personal spawn at (410, 465) | 2,344 | 39 sections, 1,170,000 tiles, 56 chests, 2,240 slots |

The comparison covers admission, both world-info packets, status, decoded tiles and section objects, chest sizes and contents, banner kills and claims, lunar shields, all six cavern monster types, spawn invitation and entry acknowledgement. The reference also sent NPC updates and buffs, game modules, event state, housing, quest and host information. The harness reports their IDs and counts. These messages remain outside the equality check.

Before the official server saved its settled terrain, the initial 15 sections differed at 241 tile positions in the classic world and 42 in the expert world. The native server serves saved liquid levels. The testkit compares them exactly. Taking the settled save gave an exact terrain match in the two runs above. The reference advances time while a player is active, so subsequent runs can also report a genuine difference in packet 7.

The two-player scenario ran on both implementations. Each observed slot activation, the same movement update, chat text with the sender’s assigned slot and RGB on both sockets, a follow-up tile section, departure and slot reuse. The reference additionally synchronizes NPCs, event modules and more player state during entry.

The offline regression world `fixtures/entry-326.wld` retains the classic world's real extended header and auxiliary sections, with a small constructed terrain and chest. The supplied server loaded it and emitted `fixtures/entry-world-data-326.bin`. The section fixture `fixtures/tile-section-326.bin` was captured separately from the classic world at tile (1600, 150). It includes chest 26.

On the classic snapshot, release benchmarks measured 11.6 ms to load and index the world, 379 µs to read and compress a spawn section, and 1.91 ms to stage, verify and publish an exact copy. A later run measured 3.5 ns per isolated calendar step and 10.2 ms to build and validate a clock-only checkpoint in memory. The checkpoint measurement includes re-parsing the resulting world. The calendar measurement covers arithmetic alone.

## Exploration and distant edits

The two-player `terraria-testkit exploration ADDR` probe passed against Rust and the installed official 1.4.6.1 server on separate fresh copies of `docs/fixtures/entry-326.wld`. Movement alone streamed nine sections in a new area, three after crossing into the next section column and four at the top left world corner. The status counts and section order matched. One player placed a wall in the newly explored region. A second player received it in their section snapshot, then placed another wall that reached the first player live. Both saved files matched on the two edited tiles after shutdown. Spectator-following terrain delivery remains open.

## Resource transfer and gameplay saves

Run this mutating scenario on disposable copies of `docs/fixtures/entry-326.wld`. The two coordinates identify the fixture chest, with an empty test cell four tiles right and one up.

```sh
cargo run -p terraria-testkit -- resources 127.0.0.1:18777 2095 232
```

Two headless clients exercised the same sequence on the Rust server and the supplied 1.4.5.8 server. Both assigned a world slot, enforced the pickup reservation, replicated a reduced stack and removed it on pickup. The clients opened a chest in turn, observed a stack of 17 stone, placed and mined stone, and rejoined to check the tile, dropped resource and chest contents. Exact item trajectories, pickup timing and tile framing are outside this comparison. The official server loaded a Rust-edited fixture after orderly shutdown and admitted a headless player.

Resource support covers dirt, grass, stone, placed wood blocks, clay, mud, ice and both sets of early metal ores. The Rust server accepts client inventory updates. Tool-power checks remain open. Ground stacks are session state. The CLI saves supported block and chest changes on Ctrl-C or Unix SIGTERM and keeps the previous image in `.terra-rs.bak`.

## Quick-stack to nearby chests

The three-player `terraria-testkit quick-stack ADDR` probe passed on Rust and the installed 1.4.6.1 server. A locked chest and a chest in use by another player report the transfer as blocked. After the player closes the chest, two concurrent transfers fill a stack of 9,996 stone to 9,999 and place the remaining 33 in the next slot. The distant chest, the empty chest, and the locked chest keep their contents. The requesting inventories, an observing socket, a late join and the saved container records agree.

Create independent worlds with `terraria-testkit quick-stack-fixture NEW_DIR` and use their `quick-stack.wld` files. Rust fills verified material stacks and places full stacks into a free slot of a nearby chest that already contains the item type. Favorites and coins stay in the source inventory. The Rust regression includes duplicate source slots and checkpoint reload. Category-based placement into chests with different item types and stack limits for other items remain incomplete.

## Crafting from nearby chests

The three-player `terraria-testkit chest-craft ADDR` probe passed on Rust and Terraria 1.4.6.2. The servers rejected a locked ingredient chest and a request that needed stone from another player's open chest. After that chest closed, a request consumed mixed wood types, stone, and both iron and lead bars across a section boundary. Both active players received the same slot updates. Two simultaneous requests then competed for ten stone. One withdrew six and the other received a rejection. A late entrant and both shutdown saves saw the remaining four and the same contents in all seven checked slots.

Create separate worlds with `terraria-testkit chest-craft-fixture NEW_DIR` and check them after shutdown with `terraria-testkit chest-craft-save FILE`. Rust validates the same 600-pixel range the stock client uses to discover chests. The native regression also checks that an exact item request and a recipe-group request cannot spend the same stack twice. The stock client owns recipe selection, local ingredients and the crafted result.

## Ground item movement

The three-player `terraria-testkit drops ADDR` probe passed on Rust and the installed 1.4.6.1 server. A dirt stack settles on stone, then reaches a platform after the stone is mined. A thrown wood stack stops against a stone wall and a floating item holds its original position. Late joins verify the three item slots and settled velocities. The active observer sees the dirt stack disappear on pickup. The Rust loopback regression also waits for both server position corrections.

The four-client `terraria-testkit drops-shaped ADDR` probe also matched the settled positions and zero velocities of seven dry drops on a half-block, all four stone slopes and both stair directions. After one slope became a half-block, the drop settled two pixels lower. A connected Rust observer received the correction, and the next entrant saw the new height on both implementations. Both shutdown saves contained the same hammered half-block and the same cleared tile from the flat-terrain scenario. The comparison ignores the world-file run-length bits when comparing individual tiles.

Create separate fixtures with `terraria-testkit drop-fixture NEW_DIR` and use their `drops.wld` files. The shape probe changes the fixture, so start with a fresh copy for each run. Continuous trajectories on connected ramps remain open.

The three-client `terraria-testkit conveyor-drops ADDR` probe matched Terraria 1.4.6.1 for flat belts in both directions and for a row of half-block belts. The drops stopped against walls with zero velocity. A drop on an inactive belt fell straight through to a lower floor. The late entrant saw all four settled stacks and both observers saw the transport pickup. The probe also placed and broke both conveyor types, verified their recovered items and confirmed that a fresh entrant saw the rebuilt belts. The Rust regression checked position corrections on the connected observer and both rebuilt belts after shutdown and reload. Make independent worlds with `terraria-testkit conveyor-fixture NEW_DIR` and run each server with its own `conveyor.wld`. Belt slopes, side and underside transport and transitions between heights remain open.

The three-client `terraria-testkit wet-drops ADDR` probe passed on Rust and the installed 1.4.6.1 server. From the same initial horizontal speed, the stone drops traveled about 19.03 pixels in water and 10.02 pixels in honey. The throw above shallow water traveled about 36.06 pixels because the item's central box stayed above the surface. Both servers settled all three at the floor with zero velocity. A connected player received the pickup removal. The Rust regression also verifies that the position corrections sent to a connected observer agree with the late entrant's snapshot. Create the pools with `terraria-testkit wet-fixture NEW_DIR` and use the resulting `wet.wld`.

The three-client `terraria-testkit lava-drops ADDR` probe matched Terraria 1.4.6.1. Both servers removed unreserved dirt and stone after they fell into deep lava and removed reserved wood after its owner released it. Both removed unreserved drops of the eight early metal ores. The late entrant saw obsidian settle after traveling about 19.03 pixels and saw stone travel about 36.06 pixels above shallow lava. Create separate worlds with `terraria-testkit lava-fixture NEW_DIR` and use their `lava.wld` files. Rust applies the verified burn rules for these unprefixed materials. Other rarity and prefix rules and special lava interactions remain open.

The three-client `terraria-testkit shimmer-drops ADDR` probe matched all 15 one-to-one ore transformations from chlorophyte through copper. Both servers preserved the stack count and item slot, sent the converted stack to the live observer and included its active cooldown for the late entrant. A one-tile pool left copper unchanged. The deep-pool stack rose above the liquid before pickup ownership was reassigned, and both servers sent the pickup removal. Create the pools with `terraria-testkit shimmer-fixture NEW_DIR` and use the resulting `shimmer.wld`. Other transformation families, decrafting and precise multi-item movement remain open.

## Ground stack transfers

The three-client `terraria-testkit stacking ADDR` probe passed against Rust and the installed 1.4.6.1 server. A wood stack of three absorbed nine from 30 pixels away and moved 22.5 pixels toward the source. Two clients received the new stack and the source removal. A stone stack of 9,996 accepted three from a stack of 12 and left nine in the source. The late entrant saw the merged and remaining stacks, two same-type drops separated by 31 pixels and two nearby drops with different pickup reservations. That entrant then saw the merged wood disappear when its newly assigned owner picked it up.

Create isolated worlds with `terraria-testkit stacking-fixture NEW_DIR` and use their `stacking.wld` files. Rust uses the same verified material limits for ground merging and nearby chest quick-stack. The Rust regression also checks prefix and shimmer-state separation and a receiver that can reach another source after moving. Other item families, active shimmer transformations and emergency stacking under slot pressure remain open. Ground drops are session state.

On the same fixture, the two-player `terraria-testkit pickup-capacity ADDR` probe passed on Rust and Terraria 1.4.6.2. A stone drop went to the farther player when the nearer player's 50 regular slots were full of dirt. Both clients saw the nearer player receive the next reservation after uploading a matching stone stack of 9,998. Filling that stack to 9,999 sent the following reservation back to the farther player. Rust applies the check to common materials with verified stack limits. Coins, ammunition, special pickups and Void Vault capacity need separate comparisons.

## Terraria 1.4.6 PC direct-IP

The installed Steam 1.4.6 build uses `Terraria329`. Its dedicated server sends ServerInfo (163) on connection, and the client uploads PlayerPlatformInfo (164) after slot assignment. Headless tests reached spawn on both servers, checked rejection of the old greeting, and repeated the two-player resource scenario using copies of a world saved by 1.4.6. The Rust listener also loads existing release-326 worlds. The release-329 world header carries its no-spiders setting in bit 5 of the final WorldData progression byte. Platform identities and other crossplay transports remain outside this direct-IP update.

Two unmodified Steam 1.4.6.2 clients joined the Rust server at once on a disposable copy of an existing 8,400 × 2,400 world. The clients used separate local character directories. Both saw the same movement, public chat, tree removal and wood block placement. The chopping character picked up the wood and placed one of the harvested blocks. Players dealt and received damage during a Green Slime fight. The save recorded one new Green Slime defeat in the bestiary.

One player used the stock Save & Exit menu. After the Rust server restarted from its own checkpoint, both clients rejoined and saw the replacement wood block and empty space above it. The saved tile at (4208, 477) changed from tree to wood, and the tile above it was empty. The returning chopping character still held the wood in its local inventory.

The Steam 1.4.6.2 update retains the `Terraria329` greeting and world version 329. The installed server and Rust passed admission, old-version rejection, world entry and the surface spawn probe. Rust made a byte-identical copy of a world saved by 1.4.6.2 and accepted a headless client on the copy.

## Tree harvesting

Ordinary and biome trunks, palms, ash and vanity trees support cuts. The server removes the detached trunk, roots and branches, publishes the resulting tile state to the cutter and observing players subscribed to the affected sections, and reserves the resulting wood for the player who made the cut. The current yield is one wood per removed tile, with a chance of one acorn for a detached forest crown. Tool-dependent bonus wood, shaking and gem-tree harvests remain open. The loopback regression cuts a jungle tree above its stump, checks the tile removals and wood on both sockets, replays the cut, reconnects a player and reloads the saved file. A separate probe harvested the same naturally generated forest tree on disposable copies of tesst. Both servers sent wood to the cutter and the observer. In that probe, Rust generated one stack of eight wood and recorded eight removed tiles. The official server generated eight stacks with variable quantities. The regression also covers grass trimming, redundant hits and one-tile corrections.

The three-player `terraria-testkit saplings ADDR` probe passed on Rust and Terraria 1.4.6.2. It planted two-tile forest saplings on grass, checked rejection on plain dirt, and used a fertilizer projectile to mature two trees. Both connected players saw the grown trunks and the same wood drop when one tree was cut. A late join saw the remaining tree, the cut site and the pending sapling. Both shutdown saves reloaded with those states. Use separate worlds created with `terraria-testkit sapling-fixture NEW_DIR` and check them after shutdown with `terraria-testkit sapling-save FILE`.

Rust also samples ordinary surface cells for natural forest growth. A regression grows an eligible sapling loaded from disk through the sampling path. The live comparison uses fertilizer so it can observe maturity promptly. Rust grows straight trunks with compatible frames and varies their height. Branching, exact clearance and random timing, alternate saplings, special-seed growth and other fertilizer types remain open.

## Ordered terrain and contested pickups

A loopback test loads a section and immediately changes it, checks that the section snapshot arrives before its update, and confirms that a second player receives the current foreground block when subscribing. Both players place and break the same test wall and see the same full tile, including the foreground block. Two concurrent break requests create one wood-wall stack. A non-owner's removal attempt restores the stack on that socket, and the owner can then pick it up once. The terrain is checked again from disk after shutdown.

Two headless clients also verified the wood-wall placement, break and single item drop on both the Rust listener and the installed official 1.4.6.1 dedicated server. Supported crafted walls include stone, wood, brick, glass and several biome woods. Naturally generated wall removal remains pending.

## Early crafting stations

The server supports placement and full-object removal for work benches, furnaces, and iron and lead anvils. It validates the floor and footprint on common terrain and platforms, replaces ordinary grass cover, and returns the authoritative footprint for a rejected placement. Breaking a supported floor block removes the station, and the station produces one item even when two clients break it together.

The same two-player placement and break probe passed on the Rust server and the installed official 1.4.6.1 dedicated server. It covered work benches, style 64 of the work-bench table, the furnace anchor, legacy lead-anvil placement, and a bench losing its floor. An automated Rust regression also covers an occupied footprint, a station that spans two sections, and reconnect and save/reload. Crafting recipes and character inventory still run in the stock client. The server synchronizes the station tiles and drops.

## Hinged doors

Two headless players on disposable worlds exercised packet 79 placement at each of the three origin rows, right and left swings, closure from the outer column, a blocked swing, breaking an open door and removing a ceiling support. The Rust and official 1.4.6.1 servers both returned wood and rich-mahogany door items. The Rust regression also checks a swing across a section boundary, a player standing in the doorway, a contested support break, late entry and saved frames. Supported styles are wood, ebonwood, rich mahogany, pearlwood and shadewood. Trapdoors, tall gates and locked doors remain open work. Rust checks the last reported player hitboxes before closing and uses a fixed closed-door frame variation.

## Online saves and administration

Two loopback tests place a tile, wait for a manual or timed save while the client stays connected, join a second player and confirm that an edit made after the save reaches the first player. They exit through the console command channel and reload both the world and its previous backup. A separate persistence test performs six consecutive publications and verifies the three previous revision numbers on disk. These checks cover the Rust operator interface and world files.

## Saved town residents

Start both servers on separate copies of the same saved town, then run the following comparison as the first join on each server. The compact entry fixture also works.

```sh
cargo run -p terraria-testkit -- compare 127.0.0.1:1242 127.0.0.1:1240 town
```

The installed 1.4.6.1 server and Rust matched all 116 observations from an official save containing 29 residents. They also matched 120 observations on the first join to copies of a save with 30 residents and stale housing records in open terrain. Both reported the resident with a manual assignment beside an exposed chest as homeless. Each slot matched on its initial NPC state, buffs, name and variation, and housing. The probe groups duplicate section and spawn announcements by slot. A loopback regression checks the saved Guide and Old Man on two successive joins. Rust checks for clearly unusable saved homes before sending housing snapshots.

The three-player `terraria-testkit housing ADDR` probe passed on Rust and Terraria 1.4.6.2. Both assigned the Guide to standing tile `[2116, 229]` in a furnished wooden room. After the builder mined a side block, an active observer and a new entrant saw the Guide become homeless. The Rust update arrives on the next simulation tick. Terraria checks housing periodically, so its probe can take about two minutes. Both shutdown saves retained the broken wall, the homeless flag and the reserved room coordinates. Terraria 1.4.6.2 opened a copy of the Rust checkpoint and reported the same homeless state and coordinates on entry.

Create separate copies with `terraria-testkit housing-fixture NEW_DIR` and check the breached worlds after shutdown with `terraria-testkit housing-save FILE`. A Rust regression also verified the assignment from an online checkpoint before the breach. Rust supports manual assignment and eviction in ordinary enclosed rooms with supported foreground boundaries, walls, furniture and lighting. The standing-tile choice uses the room center and available floor space. Vanilla's broader room scoring, specialized housing rules, automatic recovery and resident relocation remain open.

On both servers, `terraria-testkit town-chat ADDR 1` verified that a second player receives the start and end of a conversation with the Guide in the compact fixture. The relay correctly identifies the sending player when the packet carries the observer's slot. The comparison covers the conversation message and has no dependency on shop or bestiary state.

The two-player resource probe also renames an open chest on close, observes the name from another socket, looks it up by position and checks the next join’s section metadata. The sequence passed on Rust and the official 1.4.6.1 server. The Rust loopback test reloads the name and stack from the saved world.


## Wooden chest placement and recovery

On the installed official 1.4.6.1 server and Rust, a newly placed regular wooden chest exposed 40 slots, protected its supports and returned item 48 on empty removal. The Rust loopback regression interleaves two players, removal, slot reuse and an online save. It reloads the remaining chest by position and checks its contents after the file compacts the chest list.

## Styled chests and dressers

The three-player `terraria-testkit containers ADDR` probe passed on the installed official 1.4.6.1 server and Rust. It checks placement and recovery for tile 21 style 3, tile 467 style 37 and tile 88 style 64. Both servers keep full containers and their supports in place. The dresser straddles a section boundary. A late join receives all three sets of frames, names and stored stacks. The saved worlds matched on the three container records and on block, frame, wall, paint and liquid data in the 21 checked tiles.

Generate separate fixtures with `terraria-testkit container-fixture NEW_DIR` and run each server on its own `containers.wld`. The drop map covers 155 frame styles from the installed version, including locked variants found in existing saves. Placement supports 144 unlocked styles on ordinary solid surfaces. The probe covers three of those styles. Dresser clothing selection remains incomplete.

## Chest locks and temple doors

The three-player `terraria-testkit locks ADDR` probe passed on the installed 1.4.6.1 server and Rust with the saved Plantera flag both clear and set. It checks lock transitions on gold and shadow chests and two biome chest styles, including a chest spanning a section boundary. A locked temple door unlocks from its lower tile and then swings open. A late join sees the chest contents and final frames. Each pair of saved files matched on the four chest records and the block, frame, wall, paint and liquid fields of all 22 checked tiles.

Generate separate fixtures with `terraria-testkit lock-fixture NEW_DIR`. Use `locks-early.wld` for the world before Plantera and `locks.wld` for the world after. Rust validates the footprint and the saved progression flag. A direct open request for a locked chest is rejected by Rust. Stock clients handle key use locally.

## World clock and enchanted dials

Two headless players observed natural dawn and dusk on the installed official 1.4.6.1 server and Rust. Both received tick zero at each transition. Phase 7 wrapped to 0 at dawn and stayed 7 at dusk. The clock probe also activated the sundial and moondial in separate runs on both servers. Both sockets observed cooldown 8 on use, cooldown 7 on transition, and a later join saw the updated phase and cooldown. To repeat, start each server on a separate disposable world saved shortly before the boundary, with the corresponding dial ready.

```sh
cargo run -p terraria-testkit -- clock 127.0.0.1:1240
```

Rust tests also cover the idle clock, save/reload, fractional time, frozen time, saved time speeds and fast-forward precedence. Sleep acceleration, live Journey power changes, random moon events and special-seed side effects remain pending.

## Saved rain

The three-player `terraria-testkit rain ADDR` probe passed on Rust and Terraria 1.4.6.2. The world started at tick 10,000 with intensity 0.6 and 240 rain ticks remaining. Both active players received the change to dry weather at tick 10,239. Late entry and both shutdown saves were dry. The native regression also checkpoints during rain, reloads the remaining timer and advances to expiration. Create disposable worlds with `terraria-testkit rain-fixture NEW_DIR` and inspect their shutdown saves with `terraria-testkit rain-save FILE`. Random rain starts, intensity changes and other weather events remain open.


## Teams, PvP settings and party chat

The three-player `terraria-testkit teams ADDR` scenario passed against the installed 1.4.6.1 server and Rust. It checked a no-team chat error, a red team member joining and switching to blue, a PvP toggle, and a third player joining after the toggle. Both teammates received the red chat and the former teammate saw the switch announcement. The third player received the subsequent public chat without receiving the private text or either team announcement. A separate official-server run recorded the localized announcement and RGB color of each team.


## Player death and respawn

The same three-player `terraria-testkit respawn ADDR` scenario passed on Rust and the installed official server. A player reported a poison death. Both active sockets received the localized death announcement, and the observer received the death and respawn packets. A third player saw zero health and the dead-player marker before respawn. After respawn a fresh join saw 150 of 300 life. The test used normal difficulty and the world spawn. Environmental death messages currently select a fixed stock phrasing. Entity or item-specific kill text, equipment effects, special spawn validation, and death-generated loot remain incomplete.

## Player hurt reports

The three-player `terraria-testkit hurt ADDR` probe passed against the installed official 1.4.6.1 server and Rust. Both relay environmental hurt, suppress cross-player hits before both players opt in, and relay enabled hits to the victim and observers. A late joiner sees 100 life during spawn protection, 87 after two immediate 13-damage reports, and 91 after the victim uploads its vitals. The probe uses an unarmored player in a classic world. Rust binds cross-player hit attribution to the sending socket and applies the interim health calculation to unmounted targets with no functional armor, accessories or buffs outside Journey worlds. Other targets supply updated health through their vitals reports.

The three-player `terraria-testkit npc-contact ADDR` probe passed on Rust and Terraria 1.4.6.2. It uses the Classic world from `terraria-testkit npc-combat-fixture NEW_DIR` and reproduces the local client's pre-hit vitals and NPC-attributed hurt sequence with an unarmored character near a Blue Slime. Two 7-damage reports reduce the late-entry snapshot from 100 to 86. A subsequent health upload of 96 reaches an active observer, and a lethal hit leaves zero life in the next snapshot. The death report delivers the localized slime name to the victim and observer. After respawn a late entrant sees 100 life.

The probe exercises multiplayer reports through headless clients. Stock clients perform collision detection and local immunity. Rust's interim health calculation covers unmounted players with empty functional equipment slots and no buffs outside Journey worlds. Slime death announcements use a fixed stock phrase with the localized name of a live Blue, Green or Rainbow Slime. Broader NPC attribution and damage modifiers remain open.

## World-loaded enemy combat

The three-client `terraria-testkit npc-combat ADDR` probe matched Terraria 1.4.6.1 for Blue and Rainbow Slimes loaded from a classic fixture. Both servers acknowledged stale-generation strikes without relaying them. After critical hits from the first player, a late entrant saw 11 of 25 and 306 of 400 life. The second player defeated both enemies, and all three connected clients saw their removal. A fresh entrant saw neither enemy. The Rust checkpoint reloaded with both defeated records removed and the town residents intact.

The three-client `terraria-testkit npc-motion ADDR` probe observed a nonlethal hit push the Blue Slime upward. Players then removed its floor and a late entrant saw it resting 96 pixels lower with the same 22 life. Both servers passed. The Rust regression also verified the connected observer's landing update and reloaded the new position and the mined floor from the shutdown save.

The three-client `terraria-testkit npc-loot ADDR` probe matched the ordinary material ranges on both servers. A defeated Blue Slime dropped 1–2 Gel and a Rainbow Slime dropped 1–20 Gel and 30–60 Rainbow Bricks. A second player received the reservation, collected the bricks and deposited the same stack in a shared chest. The fresh entrant saw the deposited stack, and the Rust regression found it after shutdown and reload. The probe checks the ranges because the rolls differ between servers.

Create separate copies with `terraria-testkit npc-combat-fixture NEW_DIR` and start each server using its own `npc-combat.wld`. The motion and loot probes change the fixture. The Rust simulation covers gravity, dry terrain collision and knockback for these two classic enemy types. Coin and rare drops, special-seed modifiers, autonomous movement for world-loaded enemies, swimming and attack validation remain open.

## Shared banner progress

The `terraria-testkit banners ADDR` probe passed on Rust and Terraria 1.4.6.2. Blue and Rainbow Slime defeats increased each shared banner tally from 49 to 50, unlocked one claim per species and announced both milestones. A late entrant saw the updated counts. Two players concurrently requested two Blue Slime Banners each. Between them they received one successful claim, and both received results accounting for their full requests. A fresh entrant saw zero Blue and one Rainbow banner available. Both saved worlds reloaded with these counts.

Create separate worlds with `terraria-testkit banner-fixture NEW_DIR`, use each `banners.wld` for one run and check it after shutdown with `terraria-testkit banner-save FILE`. Rust also tracks Green Slime defeats using the installed server's banner ID and threshold. Claim requests can consume available banners from existing saves. Banner buffs and tallies for other enemies remain open.

The same probe also verifies that Blue Slime's saved bestiary total of 127 arrives during entry, advances to 128 on both connected clients, and reaches a late entrant along with Rainbow Slime's first kill. Both checkpoints retained both totals. Terraria 1.4.6.2 opened a copy of the Rust checkpoint and sent both totals during entry. Rust uses the Green Slime ID observed in the installed server's surface-spawn saves. Other bestiary kill records, sightings and conversations survive checkpoints. Their gameplay updates and entry synchronization remain open.

## Surface enemy spawning

The three-client `terraria-testkit surface-spawns ADDR` probe passed on Rust and Terraria 1.4.6.2. Two players moved to an open grass clearing and saw the same naturally spawned daytime slime outside their view. A late entrant saw the same slot and generation. One player approached the slime and both observers saw the kill and its Gel drop. The native regression covers generation changes on slot reuse, rejection of an old hit, a join in progress during slot reuse and out-of-range removal without a save edit.

Run the probe on separate `surface-spawns.wld` copies created by `terraria-testkit surface-spawn-fixture NEW_DIR`. The comparison checks the spawn band, species, life and shared state. Exact spawn timing and species distributions, indoor and wet environments, other biomes, night, events, and Hardmode spawns remain open.

On the same fixture, `terraria-testkit surface-hops ADDR` verified a daytime slime hopping toward its original target, appearing in motion to a late entrant, then changing direction toward a nearer player after taking a hit. Both servers also passed the shared fight and loot checks. The native regression checks the two short hops, the higher third hop, and the change of target. The probe covers dry, open terrain. Liquid behavior and precise trajectories over complex terrain remain open.

## Client projectile messages

The `terraria-testkit projectiles ADDR` probe passed against the installed official 1.4.6.1 server and Rust. Two players verified wooden arrow and bullet updates, owner removals and rejection of removal by another player. Two subsequent entrants observed a basic hook and a wooden fishing bobber before the spawn invitation, and all live owned projectiles after the invitation, including a bullet. The second entrant received neither copy of the hook after it was removed. Rust regressions also check generation wrap, slot reuse between snapshots, cleanup on disconnect and the shared slot limit. The comparison checks projectile type and identity during entry because the reference advances positions and AI during the transfer. Projectile physics, collisions, damage and additional projectile families remain incomplete.

## Sign editing and persistence

The `terraria-testkit signs ADDR` probe passed on the installed 1.4.6.1 server and Rust. It reads a sign spanning a section boundary from its bottom-right tile, changes its text, opens a second sign whose text record is missing, and checks both texts on a late join. The probe uses multiline Unicode. The official server also opened a copy of the Rust checkpoint and returned both saved texts from their original tile anchors.

The three-player `terraria-testkit sign-lifecycle ADDR` probe passed on both servers. It checks all five ordinary sign mounts, including a sign that spans two sections, and confirms that replacing a destroyed sign starts with blank text. It also removes a sign by mining its floor support and removes another by breaking a backing wall. The saved worlds match on the four remaining sign records and the block, frame, wall, paint and liquid fields of 20 checked cells. The Rust regression reloads the checkpoint.

Create separate disposable fixtures with `terraria-testkit sign-fixture NEW_DIR`, then start each server on its own `signs.wld`. Rust limits each new text edit to 4,096 UTF-8 bytes. Placement and recovery cover ordinary tile-55 signs. Special sign furniture and support changes other than mining remain incomplete.

## Liquid cell synchronization

The `terraria-testkit liquids ADDR` probe passed on the installed 1.4.6.1 server and Rust. It fills four sealed cells with 200 units each of water, lava, honey and shimmer, drains the water, and verifies the resulting terrain on a late join. The loopback regression saves the same changes and reloads the world to verify all four cells. Create separate disposable fixtures with `terraria-testkit liquid-fixture NEW_DIR` and start each server on its own `liquids.wld`. This comparison covers client-reported amounts in sealed cells.

The three-player `terraria-testkit water-flow ADDR` probe passed on Rust and Terraria 1.4.6.2. Removing the gates let 255 units of water, lava, honey and shimmer drain through separate shafts. Each liquid settled at 85 units in each of three basin cells. The water basin crossed a section boundary. Falling water into lava, honey and shimmer formed Obsidian, Honey Block and Aetherium respectively. Falling honey into lava formed Crispy Honey Block. Mining one Obsidian block yielded the same item on both connected sockets. The late entrant and both shutdown saves matched all four basins and all five reaction sites. Create separate `water-flow.wld` fixtures with `terraria-testkit water-flow-fixture NEW_DIR` and inspect their shutdown saves with `terraria-testkit water-flow-save FILE`.

Rust advances all four liquids in open channels, through platforms and past inactive blocks. The fixed work budget and per-liquid intervals determine spill timing. The native regression saves and resumes a falling column of each liquid and checks the final amounts. Exact flow timing, horizontal liquid reactions, evaporation and most furniture interactions remain open.

## Hammer shapes and wire edits

The `terraria-testkit construction ADDR` probe passed on the installed 1.4.6.1 server and Rust. It checks half-block toggling, all four slopes, chest support, placement of four wire colors, and recovery of wire and an actuator. A repeated wire cut yields no second drop. The late join and Rust save/reload check the resulting flags, including wires routed through air. Create separate disposable fixtures with `terraria-testkit construction-fixture NEW_DIR` and run each server on its own `construction.wld`. Platform framing and the full support rules for other furniture remain incomplete.

The same probe also presses a one-tile switch three times on an ordinary wire circuit that crosses a section boundary. The fixture includes a loop, an actuator reached by two colors, and an isolated actuator. Both servers toggle the single-color target once per press, and the two-color target finishes in its original state. The isolated actuator responds to the direct actuator tool. A late join and Rust checkpoint retain the resulting switch frame and actuator flags. Rust caps a pulse at 4,096 connected wire visits across all colors. Timers, logic gates, junction routing and other mechanisms remain incomplete.

The three-player `terraria-testkit pumps ADDR` probe passed on Rust and Terraria 1.4.6.2. Both connected sockets saw water, lava, honey and shimmer fill four empty outlets across a section boundary. In another circuit, the outlet took exactly its remaining 110 units of water and the inlet retained 910. An outlet containing honey accepted no water, and an outlet wired in a different color stayed dry. The probe placed an inlet and an outlet on stone and mined the inlet from its far corner across a section boundary. Both players saw the same recovered item. Late entry and both shutdown saves matched the liquid amounts and the two edited pump sites. Create separate worlds with `terraria-testkit pump-fixture NEW_DIR` and inspect their shutdown saves with `terraria-testkit pump-save FILE`. The comparison covers one inlet and outlet per circuit. Branched routes, mixed-volume open reservoirs and specialized supports need further comparison.

## Platforms and stairs

The `terraria-testkit platforms ADDR` probe passed on the installed 1.4.6.1 server and Rust. It joins three players, bridges a section boundary with platforms, removes the middle piece, and confirms recovery of both a wooden platform and a style-2 platform. It also checks the two slope directions and the frame of a lower landing. The eight checked tiles in the saved worlds match after normalizing run-length and optional header bits. The loopback regression reloads the Rust checkpoint.

To repeat, start both servers on separate copies of `docs/fixtures/entry-326.wld`. The implementation recognizes the 70 platform style IDs from the reference's item mapping. The current comparison covers styles 0 and 2 and ordinary terrain joins. Platform transitions around unusual adjacency, including exotic blocks or shaped supports, still need broader comparison.

## Angler quest status

The three-character `terraria-testkit angler ADDR` probe passed on the installed 1.4.6.1 server and Rust. It checks one returning character with a saved completion, one new completion reported twice, a third character with no completion, and a reconnect under the same name. The official server also loaded a copy of the Rust checkpoint and returned both completion flags to `terraria-testkit angler-saved ADDR`.

Create separate disposable fixtures with `terraria-testkit angler-fixture NEW_DIR` and start each server on its own `angler.wld`. The Rust clock regression verifies that completion records clear at dawn and persist through dusk.

The three-player `terraria-testkit angler-rotation ADDR` probe passed on Rust and Terraria 1.4.6.2. The world started shortly before dawn with a saved Hardmode quest and one completed character. At dawn both servers chose an eligible quest for the pre-Hardmode Crimson world and cleared completion. All three players on each server saw its new quest, and each save reloaded the quest observed live. The comparison allows different random draws. Create fixtures with `terraria-testkit angler-rotation-fixture NEW_DIR` and check saves with `terraria-testkit angler-rotation-save FILE`. Angler rewards still need a separate comparison.
