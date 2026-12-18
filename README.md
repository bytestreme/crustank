# crustank

Multiplayer tanks in the browser. The server, the game rules and the bots are written in Rust. One of the bots is a neural network trained from scratch in this repository.

**[Play it in the browser](https://164-92-195-97.sslip.io)** against bots with a neural network. Arrow keys move the tank, space fires; a phone gets a joystick and a fire button. The server is in Frankfurt. Or [watch the whole map](https://164-92-195-97.sslip.io/?watch) without playing. The same server runs a second game, [bombers](https://164-92-195-97.sslip.io/bombers).

![A battle recorded in the browser](docs/battle.gif)

- One world for everyone, up to 1024×1024 tiles, 30 ticks per second.
- Bots play around the clock. When the first person joins, the game starts over with all the walls back and every score at zero.
- The same rules crate runs on the server, in the browser as WebAssembly, inside the bots and as a Python module for training.
- 4,000 connections on a laptop: the median tick takes 1.3 ms out of the 33 ms available.
- In a battle with scripted A* bots, the network makes 2.9 kills per death and they make 0.5.

## Bombers

A second game on the same server, protocol and page, with its own rules:

![Bombers in the browser](docs/bombers.png)

```bash
WORLD=64 cargo run --release -p crustank-server
cargo run --release -p crustank-bots -- 10 bomb-mix ws://127.0.0.1:3000/bombers/ws
```

A bomb burns for two and a half seconds and explodes in a cross. Bricks hide upgrades (more bombs, longer flames, speed) and grow back after 20 seconds when nobody is near. With 24 bots on 44×44 cells that keeps 35–46% of the bricks standing; at 40 seconds it was 20–35% ([#67](https://github.com/bytestreme/crustank/issues/67)).

Half of the bots are a neural network, the other half are planners.

### The planner

It plans in time as well as in space. For every cell nearby it works out when it will be on fire, chain explosions included, which leaves windows when the cell is safe. A search over these windows finds the earliest moment it can be anywhere without burning, waiting for the flames to go out where that is quicker ([safe interval path planning](https://www.cs.cmu.edu/~maxim/files/sipp_icra11.pdf)). A bomb is placed only if a way out remains, and gladly if an opponent has none.

A bot with a slow connection sees the past. It replays its own unconfirmed commands with the rules of the game, as the browser does, and plans from where it will be when the next command arrives.

`WORLD=112 cargo run --release -p crustank-pilot --example bombers` plays without a network. 40 bots with delays from 0 to 390 ms, five minutes on a map of 56×56 cells: 164 kills, 26 deaths from a bot's own bomb, and a decision takes 39 µs. A bot on its own did not die once in half an hour.

### The network

It learned from the planner and then left it behind. Five minutes through the server, 12 networks and 12 planners in one world, everyone against everyone, delays up to 230 ms: **108 points to 14**.

The network sees 13×13 cells around it as a picture of 12 layers: walls, bricks, bombs, when each cell catches fire and when it is safe again, where it can get alive and how soon, upgrades, opponents. Three small convolutional layers read the picture, 223 thousand parameters in all, and seven and a half times a second it picks one of ten actions: stand or walk in one of four directions, with or without a bomb.

**Why it is not afraid of bombs.** A well-known trap of this game: a beginner mostly kills itself, learns that bombs are bad and stops placing them. Two things prevent it here. The same search the planner uses checks every action, and the ones that leave no way out cannot be chosen while there is another. And the network starts as a copy of the planner, not from nothing.

| | One on one: kills, deaths | 12 on 12: kills, deaths | Kills per death, 12 on 12 |
| --- | --- | --- | --- |
| Planner against planner | 90, 104 | 208, 236 | 0.9 |
| After copying the planner, 6 million decisions | 41, 149 | 170, 213 | 0.8 |
| After 37 million more against the planner and its own past | 139, 43 | 373, 242 | 1.5 |
| After another 30 million, standing targets included | 205, 59 | 496, 287 | 1.7 |

All of these are games against the planner without a network, two minutes each, with random delays of up to 400 ms. The last one is in the game.

While nobody is in sight the planner is at the wheel: it collects upgrades and looks for company. On its own the network wandered about and rarely found anyone. It also still needs longer than the planner to finish off someone who does not move.

Everything took about two and a half hours on the laptop's GPU. A shorter version:

```bash
.venv/bin/python gym/bomber_imitate.py pupil
.venv/bin/python gym/bomber_train.py mine --start pupil --millions 12
.venv/bin/python gym/bomber_matches.py mine
.venv/bin/python gym/bomber_export.py mine --to mine
cargo run --release -p crustank-bots -- 5 bomb-net bots/nets/mine.onnx ws://127.0.0.1:3000/bombers/ws
```

The Python setup is the same as for [tanks](#train-your-own).

## Run it

You need Rust (built with 1.100), Node.js 22.12 or newer, and [wasm-pack](https://github.com/wasm-bindgen/wasm-pack), which builds the part of the page written in Rust:

```bash
cargo install wasm-pack --locked
```

Start the server:

```bash
WORLD=64 cargo run --release -p crustank-server
```

Start the page from a second terminal:

```bash
cd client
npm ci
npm run dev
```

Open http://127.0.0.1:8080. Arrow keys move the tank, space fires. With `?watch` at the end you see the whole map and do not play. The page reloads by itself when you change it. After a change in the rules or in `wasm` run `npm run wasm`. `npm run build` puts a page ready for any web server into `client/dist`.

Add five opponents from a third terminal:

```bash
cargo run --release -p crustank-bots -- 5 net
```

| Bot mode | What it does |
| --- | --- |
| `net` | the trained network; a path to another `.onnx` file works too |
| `hunt` | finds a route with A*, breaks bricks on the way, shoots when the line is clear |
| `mix` | half of them networks, half A* |
| `wander` | drives and shoots at random |
| `load` | the same, but does not follow the battle; for load tests |
| `bomb` | plays bombers with the planner, needs the address of that game: `-- 10 bomb ws://127.0.0.1:3000/bombers/ws` |
| `bomb-net`, `bomb-mix` | the same with the network, or half of them networks, half planners |

The leaderboard tells bots from people, and networks from A*. Bots next to the server would have no ping at all, so `DELAY_STEP=10` gives the first one no delay, the second one 10 ms there and back, the third one 20, and so on; the leaderboard shows it.

Server settings are environment variables: `GAME` (`tanks,bombers` by default: the first one is at the root, each has a path of its own, `/tanks` and `/bombers`; `epoll` and `io_uring` serve one game at a time), `WORLD` (side in tiles, 128 by default, or `classic` for a small hand-made map of tanks), `BOMBERS_WORLD` (the same as `WORLD` by default), `SEED`, `HOST` (127.0.0.1 by default, `0.0.0.0` opens the server to the network), `PORT`, `WEBTRANSPORT` (an address with a port, the same as WebSocket by default), `CERTIFICATE` and `CERTIFICATE_KEY` (PEM files for WebTransport, otherwise the server makes its own certificate) and, on Linux, `TRANSPORT` (`tokio` by default, `epoll` or `io_uring`). If you change the address or the port, tell the page, `http://127.0.0.1:8080/?server=127.0.0.1:3001`, and the bots: `-- 5 net ws://127.0.0.1:3001/ws`, or `https://127.0.0.1:3001/wt` for WebTransport.

## Run it on a server

On a fresh Ubuntu 24.04, x64:

```bash
git clone https://github.com/bytestreme/crustank.git
sudo crustank/deploy/install.sh
```

The script downloads what GitHub Actions built from `main`, sets up the firewall, and starts the game, the bots, the flood shield, and Caddy, which serves the page and keeps the HTTPS certificate fresh. The game opens at `https://1-2-3-4.sslip.io` for a server with the address 1.2.3.4.

With a domain of your own that points at the server:

```bash
sudo DOMAIN=tanks.example.com crustank/deploy/install.sh
```

Settings are in `/etc/crustank.env`. Run the script again to update.

## How it works

**Rules.** `tanks` and `bombers` use only integers and depend on nothing but `core`. `step(&mut State, &Inputs)` moves the world one tick forward, and the same inputs always give the same result.

**Server.** One task owns the world and advances it 30 times a second. Each connection is a separate task that receives the latest published world and works out what its own client does not know yet. A slow client skips ticks and never holds up the game.

**Protocol.** Protobuf over WebTransport, or over WebSocket where WebTransport is not available. A client receives only what is near its tank.

- WebTransport may lose messages, so every update is a full picture of the surroundings: a lost one is replaced by the next. Walls and the leaderboard go through a reliable stream. A player's message repeats all the commands the server has not confirmed yet.
- WebSocket loses nothing, so it carries only changes: tanks that moved, new bullets, 16×16 blocks of walls where something broke. Bullets are sent once, and the client flies them itself.

**Prediction.** The browser applies your key presses immediately, using the same Rust code as the server. When the server confirms a command, the browser starts from the confirmed position and replays the commands that are still on their way. Other tanks are drawn two ticks in the past, so that they move smoothly between updates.

**Lag compensation.** A shot carries the tick the player was looking at. The server checks the bullet against the positions the tanks had then, up to 8 ticks back.

**Cheating.** Clients send key presses, never positions. The server takes one command per player per tick, so sending commands faster does not make a tank faster.

The page shows how the connection is doing, in the spirit of `net_graph`: ping, traffic both ways, the size of a message, **loss** (updates that never arrived) and **choke** (updates the server held back because the connection was not keeping up; only the server knows about those). On the graph one bar is one update: orange came late, red was lost, purple was held back. Next to it are the figures of the server (open connections, ticks a second, the time one takes), its machine, and the flood shield.

To see what each part does, add an artificial delay and switch the parts off one by one: `http://127.0.0.1:8080/?lag=200&predict=0`. The switches are `lag` (round trip in ms), `predict=0`, `smooth=0`, `rewind=0` and `transport=websocket`.

## Load

Release build in a Linux VM on an Apple M3 Pro, world of 256×256 tiles, players over WebSocket. The server has 4 cores, the bots run on other cores of the same machine. Average of three runs:

| | 1,000 connections | 4,000 connections |
| --- | --- | --- |
| Tick, median | 0.8 ms | 1.3 ms |
| Tick, p99 | 1.2 ms | 1.7 ms |
| Server CPU (100% is one core) | 85% | 195% |
| Memory | 14 MB | 46 MB |
| Traffic to each client | 5.4 KB/s | 15 KB/s |

What individual changes gave. Each was measured right before and right after it was made, and the game has changed since, so the numbers do not add up to the table above.

| Change | Measured | Before | After |
| --- | --- | --- | --- |
| Protobuf instead of JSON | traffic, two idle players | 4,110 B/s | 960 B/s |
| Changes instead of full snapshots | the same | 960 B/s | 150 B/s |
| Only what is near the player | traffic per client, 1,000 bots | 420 KB/s | 3.3 KB/s |
| Confirmations inside the update, not as separate messages | server CPU, 1,000 bots | 145% | 100% |
| Grid lookup instead of scanning all tanks | tick, 4,000 bots | 8.6 ms | 4.9 ms |
| Reading the input queue as it fills, not once per tick | updates per client, 6,000 bots | 3/s | 30/s |
| A 1 KB read buffer per connection instead of the library's 128 KB ([#1](https://github.com/bytestreme/crustank/issues/1)) | server CPU, 4,000 bots, Linux VM | 264% | 191% |
| the same ([#1](https://github.com/bytestreme/crustank/issues/1)) | server memory | 555 MB | 44 MB |
| Sending every update at once, `TCP_NODELAY` ([#6](https://github.com/bytestreme/crustank/issues/6)) | gap between updates at 100 ms delay, p95 | 107 ms | 37 ms |
| Room for 4,096 waiting connections instead of 128 ([#8](https://github.com/bytestreme/crustank/issues/8)) | 4,000 players connect at once, the last one is in | 2.3–4.2 s | 0.08 s |
| WebTransport instead of WebSocket ([#13](https://github.com/bytestreme/crustank/issues/13)) | pauses of 100 ms and more at 3% of packets lost, per player a minute | 54 | 0.4 |
| Throwing away commands that piled up ([#23](https://github.com/bytestreme/crustank/issues/23)) | answer to a command after the network stopped for 0.4 s | 126 ms | 31 ms |
| Prediction in the browser | key press to movement at 200 ms delay | 271 ms | 33 ms |

### tokio, epoll and io_uring

On Linux the server can work without tokio, on a loop written by hand. Every thread has its own loop, a player stays on one thread for good, and the game has a thread of its own. The game, the protocol and the WebSocket library are the same in all three.

- `TRANSPORT=epoll` ([#3](https://github.com/bytestreme/crustank/issues/3)) asks the kernel which connections are ready, then reads and writes each of them.
- `TRANSPORT=io_uring` ([#5](https://github.com/bytestreme/crustank/issues/5)) hands the kernel all the sends of a tick in one call and receives without a call per message. It needs Linux 6.1.

Linux VM, 4 cores for the server, bots on other cores, average of four runs:

| | tokio | epoll | io_uring |
| --- | --- | --- | --- |
| Server CPU, 1,000 bots | 82% | 66% | 67% |
| Server CPU, 4,000 bots | 198% | 160% | 155% |
| System calls a second, 4,000 bots | 370,000 | 258,000 | 18,000 |
| Memory, 4,000 bots | 45 MB | 39 MB | 62 MB |

The step from tokio to epoll comes from threads that no longer wake each other. io_uring makes 14 times fewer system calls than epoll, but that saves only 3% of the CPU: the kernel spends its time on TCP itself, not on getting in and out.

`bench/load.sh io_uring 4000` repeats the measurement on a Linux machine with ten cores.

### WebSocket and WebTransport on a bad network

TCP delivers everything in order, so one lost packet holds back all the updates after it. WebTransport works over UDP and does not wait ([#13](https://github.com/bytestreme/crustank/issues/13)).

Ten players, a minute each, 100 ms round trip:

| Packets lost | | WebSocket | WebTransport |
| --- | --- | --- | --- |
| 0% | pauses of 100 ms or more, per player a minute | 0 | 0 |
| 1% | pauses | 18 | 0.1 |
| | the longest | 183 ms | 102 ms |
| 3% | pauses | 54 | 0.4 |
| | the longest | 354 ms | 102 ms |

It costs the server more, because every packet is encrypted and every player has a QUIC connection to keep. Server on tokio, average of three runs:

| | WebSocket | WebTransport |
| --- | --- | --- |
| Server CPU, 1,000 bots | 85% | 127% |
| Server CPU, 4,000 bots | 195% | 298% |
| Memory, 4,000 bots | 46 MB | 385 MB |

The page tries WebTransport first and falls back to WebSocket. The epoll and io_uring transports serve only WebSocket, and only players, not spectators.

All WebTransport players share one UDP socket. With thousands of them Linux needs a larger limit for its buffer, or packets get lost on the server itself:

```bash
sudo sysctl -w net.core.rmem_max=4194304 net.core.wmem_max=4194304
```

`bench/loss.sh` repeats the first table, `PROTOCOL=webtransport bench/load.sh tokio 4000` the second.

### Under a flood

`shield` is a small eBPF program that the kernel runs in the network driver, before it does anything else with a packet ([#12](https://github.com/bytestreme/crustank/issues/12)). It counts the packets that every address sends to the port of the game and drops what is over the limit. Everything else, SSH included, passes untouched.

The game, the players and the flood live in separate network namespaces of a Linux VM, and one core handles the incoming packets. The flood comes from one address: 1.2 million TCP SYN packets a second, or 1.4 million UDP packets, close to a full gigabit. Five runs each:

| | No flood | Flood | Flood and `shield` |
| --- | --- | --- | --- |
| WebSocket, SYN flood: the longest pause between updates | 44 ms | 1.4–6.4 s | 44 ms |
| WebSocket, SYN flood: answer to a command, p99 | 38 ms | 0.04–7.2 s | 27–72 ms |
| WebTransport, SYN flood: players who got in, of 100 | 100 | 0 in four runs, 86 in one | 79–96 |
| WebTransport, UDP flood: players who got in, of 100 | 100 | 50–68 | 100 |
| UDP flood: work of the server for nothing | | 58–60% of a core | 1% |

A UDP flood does not disturb those who already play, with the shield or without it.

It needs Linux, nightly Rust and [bpf-linker](https://github.com/aya-rs/bpf-linker), which in turn needs LLVM:

```bash
rustup toolchain install nightly --component rust-src
cargo install bpf-linker
cargo build --release -p crustank-shield
sudo PORT=3000 LIMIT=1000 target/release/crustank-shield eth0
```

A player sends 30 to 50 packets a second, so the default limit of 1,000 leaves room for about twenty players behind one address. `LIMIT=0` only counts. The program leaves the driver when the loader stops. With `STATE=<file>` the shield writes its figures there every second, and the server started with `SHIELD=<the same file>` shows them on the page.

This helps against one or a few noisy IPv4 addresses. A flood from thousands of addresses, or one that fills the whole channel, has to be stopped by the hosting provider.

`sudo bench/flood.sh` repeats the table; it needs `hping3` and floods nothing but its own namespaces.

### Repeat it

To repeat a load test, raise the file limit in both terminals with `ulimit -n 20000`, start the server with `WORLD=256`, then:

```bash
cargo run --release -p crustank-bots -- 1000
```

The server prints tick times and traffic every five seconds, the bots print the pauses between updates and how soon the server answers a command.

On macOS stay at about a thousand bots: its loopback interface has a short queue and drops packets above that ([#19](https://github.com/bytestreme/crustank/issues/19)). On Linux use `bench/load.sh tokio 4000`.

## The neural network in tanks

All bots connect the same way as a browser and receive exactly what it receives.

The network looks at 265 numbers: its own tank, the four nearest enemies and how long each has stood still, incoming bullets, distances to walls, the next step of a route to the nearest enemy, and the walls around. Seven and a half times a second it picks one of ten actions: stand or drive in one of four directions, with or without firing. It has two hidden layers of 256 neurons and was trained for 120 million decisions with PPO, written here in PyTorch.

It trained in fields of 2 to 16 tanks against scripted bots and its own past versions, with control delays like those in the real game. In the game it runs inside the Rust bot through [tract](https://github.com/sonos/tract), without Python.

### How it learns

![The same battle played by networks of different ages](docs/ages.gif)

Six snapshots of one training run play the same battle on the same map. The yellow tank is the network. The red one is the hunter, the green ones drive at random. The hunter and the random bots never change; only the network does.

| Trained for | Kills | Deaths |
| --- | --- | --- |
| nothing | 2.5 | 3.8 |
| 500 thousand decisions | 3.9 | 4.2 |
| 1 million | 4.4 | 4.4 |
| 2 million | 5.2 | 4.2 |
| 8 million | 6.1 | 2.6 |
| 40 million | 7.6 | 1.6 |

These are averages of 64 battles, 20 seconds each, and the picture shows the battle closest to them. First the network learns to shoot at what it sees, and only later to stay alive. The network in the game trained three times longer.

### How it plays

A live match through the server: 30 networks and 30 hunters in one world, everyone against everyone, 92 seconds.

| | Kills | Deaths | Kills per death |
| --- | --- | --- | --- |
| Networks | 665 | 227 | 2.9 |
| Hunters | 432 | 832 | 0.5 |

One on one in simulation, the network makes 1,652 kills to the hunter's 334.

Some things that went wrong on the way:

- Training against one opponent after another made the network forget the earlier ones. It now meets all of them at once.
- Playing against itself, it learned to avoid fights, and most rounds ran out of time. A small price for every decision fixed that.
- It has no memory, so it could not tell a parked tank from one about to shoot, and kept waiting beside it. Adding the time each enemy has stood still, along with more practice against parked tanks, raised its kills against them from 216 to 1,272.
- It still hesitates near some parked tanks. If the nearest enemy has not moved for three seconds, or no enemy is visible, the A* bot takes over.

### Train your own

You need [uv](https://docs.astral.sh/uv/). The Python packages take about 800 MB.

```bash
uv venv --python 3.13 .venv
uv pip install --python .venv/bin/python maturin gymnasium numpy torch onnx onnxruntime onnxscript pillow
./gym/build.sh
```

Train a small network, export it and let it into the game:

```bash
.venv/bin/python gym/train.py mine --millions 5
.venv/bin/python gym/export.py mine
cargo run --release -p crustank-bots -- 5 bots/nets/mine.onnx
```

On the laptop above, five million decisions take a minute and a half, and the result is already about even with the hunter.

`gym/matches.py mine` plays a saved network against the scripted bots. `gym/tournament.py` rates several networks against each other.

Training keeps snapshots along the way, more often at the start. The picture above comes from a longer run, about a quarter of an hour:

```bash
.venv/bin/python gym/train.py ages --millions 40 --death 0.5
.venv/bin/python gym/ages.py ages
```

## Layout

| Path | Contents |
| --- | --- |
| `core` | what any game on a tiled field needs: map, grid, visible area, input |
| `tanks` | the rules of tanks |
| `bombers` | the rules of bombers, the second game |
| `proto`, `protocol` | message schema and the Rust types generated from it |
| `server` | WebSocket and WebTransport server, game loop; `rules.rs` is all it knows about a game |
| `wasm` | the rules for the browser |
| `client` | the page: PixiJS, plain JavaScript, built with Vite |
| `pilot` | what a bot sees and how it decides: A*, hunter, network input |
| `bots` | bot client, load generator, network runner |
| `shield`, `shield-ebpf` | flood protection: the loader and the program for the kernel |
| `deploy` | services and the install script for a server |
| `bench` | load, packet loss and flood tests for Linux |
| `gym` | training: Python module in Rust, PPO, tournament |

## Tests

```bash
cargo test
```

The training module needs the Python setup above:

```bash
cargo test --workspace
for test in ppo rivals tournament ages bombers; do .venv/bin/python gym/test_$test.py; done
```

## Not done yet

- Your own bullets appear only after the server confirms the shot; only movement is predicted.
