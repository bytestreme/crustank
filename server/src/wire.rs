use bytes::Bytes;
use crustank_core::{Bullet, Direction, Input, Tank, Tile, VIEW_TILES};
use crustank_protocol::{
    self as protocol, ClientMessage, Pilot, ServerMessage, client_message, server_message::Kind,
};
use prost::Message;

use crate::{
    game::{Command, Profile},
    view::{CHUNK_TILES, Ranking, chunks_per_side},
};

const LONGEST_PING: u32 = 9999;

pub fn welcome(id: u32, field_tiles: u32) -> Bytes {
    greeting(id, field_tiles, VIEW_TILES as u32)
}

pub fn spectator_welcome(field_tiles: u32) -> Bytes {
    greeting(0, field_tiles, field_tiles)
}

fn greeting(id: u32, field_tiles: u32, view_tiles: u32) -> Bytes {
    encode(Kind::Welcome(protocol::Welcome {
        protocol: protocol::VERSION,
        id,
        field_tiles,
        view_tiles,
        chunk_tiles: CHUNK_TILES as u32,
    }))
}

pub fn delta(delta: protocol::Delta) -> Bytes {
    encode(Kind::Delta(delta))
}

pub fn snapshot(snapshot: protocol::Snapshot) -> Bytes {
    encode(Kind::Snapshot(snapshot))
}

pub fn walls(walls: protocol::Walls) -> Bytes {
    encode(Kind::Walls(walls))
}

pub fn leaderboard(ranking: &Ranking, id: u32) -> Bytes {
    encode(Kind::Leaderboard(protocol::Leaderboard {
        players: ranking.places.len() as u32,
        top: ranking.top.clone(),
        own: ranking.places.get(&id).copied(),
        teams: ranking.teams.clone(),
    }))
}

pub fn tank(tank: &Tank) -> protocol::Tank {
    protocol::Tank {
        id: tank.id,
        x: tank.x as u32,
        y: tank.y as u32,
        direction: direction(tank.direction) as i32,
    }
}

pub fn bullet(bullet: &Bullet) -> protocol::Bullet {
    protocol::Bullet {
        id: bullet.id,
        x: bullet.x as u32,
        y: bullet.y as u32,
        direction: direction(bullet.direction) as i32,
    }
}

pub fn chunk(tiles: &[Tile], size: i32, index: usize) -> protocol::Chunk {
    let per_side = chunks_per_side(size);
    let first_column = index as i32 % per_side * CHUNK_TILES;
    let first_row = index as i32 / per_side * CHUNK_TILES;

    let mut packed = vec![0; (CHUNK_TILES * CHUNK_TILES / 4) as usize];
    for cell in 0..CHUNK_TILES * CHUNK_TILES {
        let column = first_column + cell % CHUNK_TILES;
        let row = first_row + cell / CHUNK_TILES;
        if column < size && row < size {
            let code = tile_code(tiles[(row * size + column) as usize]);
            packed[(cell / 4) as usize] |= code << (cell % 4 * 2);
        }
    }
    protocol::Chunk {
        index: index as u32,
        tiles: packed,
    }
}

pub fn profile(query: Option<&str>) -> Profile {
    let setting = |name: &str| {
        let mut settings = query?.split('&').filter_map(|pair| pair.split_once('='));
        settings
            .find(|&(key, _)| key == name)
            .map(|(_, value)| value)
    };
    let pilot = match setting("bot") {
        Some("neural") => Pilot::Neural,
        Some("hunter") => Pilot::Hunter,
        Some(_) => Pilot::Random,
        None => return Profile::default(),
    };
    let delay = setting("delay").and_then(|delay| delay.parse().ok());
    Profile {
        pilot,
        ping_ms: delay.unwrap_or(0).min(LONGEST_PING),
    }
}

pub enum Request {
    Command(Command),
    Commands(Vec<Command>),
    Ping { id: u32, last_ms: u32 },
}

pub fn request(bytes: &[u8]) -> Option<Request> {
    Some(match ClientMessage::decode(bytes).ok()?.kind? {
        client_message::Kind::Input(input) => Request::Command(command(input)?),
        client_message::Kind::Inputs(inputs) => {
            Request::Commands(inputs.inputs.into_iter().filter_map(command).collect())
        }
        client_message::Kind::Ping(ping) => Request::Ping {
            id: ping.id,
            last_ms: ping.last_ms.min(LONGEST_PING),
        },
    })
}

pub fn pong(id: u32) -> Bytes {
    encode(Kind::Pong(protocol::Pong { id }))
}

pub fn status(status: protocol::Status) -> Bytes {
    encode(Kind::Status(status))
}

fn command(input: protocol::Input) -> Option<Command> {
    let direction = match input.direction {
        Some(value) => Some(match protocol::Direction::try_from(value).ok()? {
            protocol::Direction::Up => Direction::Up,
            protocol::Direction::Down => Direction::Down,
            protocol::Direction::Left => Direction::Left,
            protocol::Direction::Right => Direction::Right,
        }),
        None => None,
    };
    Some(Command {
        sequence: input.sequence,
        seen_tick: input.seen_tick,
        input: Input {
            direction,
            fire: input.fire,
            rewind: 0,
        },
    })
}

fn direction(direction: Direction) -> protocol::Direction {
    match direction {
        Direction::Up => protocol::Direction::Up,
        Direction::Down => protocol::Direction::Down,
        Direction::Left => protocol::Direction::Left,
        Direction::Right => protocol::Direction::Right,
    }
}

fn tile_code(tile: Tile) -> u8 {
    match tile {
        Tile::Empty => 0,
        Tile::Brick => 1,
        Tile::Concrete => 2,
    }
}

fn encode(kind: Kind) -> Bytes {
    ServerMessage { kind: Some(kind) }.encode_to_vec().into()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn bots_tell_who_they_are_and_people_do_not() {
        let bot = |pilot, ping_ms| Profile { pilot, ping_ms };

        assert_eq!(profile(Some("bot=neural&delay=30")), bot(Pilot::Neural, 30));
        assert_eq!(profile(Some("delay=20&bot=hunter")), bot(Pilot::Hunter, 20));
        assert_eq!(profile(Some("bot=other&delay=x")), bot(Pilot::Random, 0));
        assert_eq!(profile(Some("delay=20")), Profile::default());
        assert_eq!(profile(None), Profile::default());
    }

    fn input(bytes: &[u8]) -> Option<Command> {
        match request(bytes)? {
            Request::Command(command) => Some(command),
            _ => None,
        }
    }

    fn decode(bytes: Bytes) -> Kind {
        ServerMessage::decode(bytes).unwrap().kind.unwrap()
    }

    fn client_input(direction: Option<i32>, fire: bool) -> Vec<u8> {
        ClientMessage {
            kind: Some(client_message::Kind::Input(protocol::Input {
                direction,
                fire,
                sequence: 41,
                seen_tick: 300,
            })),
        }
        .encode_to_vec()
    }

    #[test]
    fn welcome_carries_version_id_and_sizes() {
        let Kind::Welcome(welcome) = decode(welcome(7, 128)) else {
            panic!("not a welcome");
        };

        assert_eq!(welcome.protocol, protocol::VERSION);
        assert_eq!(welcome.id, 7);
        assert_eq!(welcome.field_tiles, 128);
        assert_eq!(welcome.view_tiles, VIEW_TILES as u32);
        assert_eq!(welcome.chunk_tiles, CHUNK_TILES as u32);
    }

    #[test]
    fn quiet_delta_is_a_few_bytes() {
        let delta = delta(protocol::Delta {
            tick: 100_000,
            ..Default::default()
        });

        assert!(delta.len() < 8);
    }

    #[test]
    fn leaderboard_carries_top_and_own_place() {
        let scores: BTreeMap<u32, u32> = (1..=20).map(|id| (id, 20 - id)).collect();

        let Kind::Leaderboard(board) =
            decode(leaderboard(&Ranking::new(1, &scores, &BTreeMap::new()), 15))
        else {
            panic!("not a leaderboard");
        };

        assert_eq!(board.players, 20);
        assert_eq!(board.top.len(), 10);
        assert_eq!(board.top[0].id, 1);
        let own = board.own.unwrap();
        assert_eq!((own.place, own.id, own.score), (15, 15, 5));
    }

    #[test]
    fn chunk_packs_four_tiles_into_a_byte() {
        let size = 32;
        let mut tiles = vec![Tile::Empty; (size * size) as usize];
        tiles[(16 * size + 16) as usize] = Tile::Brick;
        tiles[(16 * size + 17) as usize] = Tile::Concrete;
        tiles[(31 * size + 31) as usize] = Tile::Concrete;

        let chunk = chunk(&tiles, size, 3);

        assert_eq!(chunk.index, 3);
        assert_eq!(chunk.tiles.len(), 64);
        assert_eq!(chunk.tiles[0], 0b1001);
        assert_eq!(chunk.tiles[63], 0b1000_0000);
        assert!(chunk.tiles[1..63].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn chunk_at_the_edge_of_a_small_world_is_padded() {
        let size = 26;
        let tiles = vec![Tile::Brick; (size * size) as usize];

        let chunk = chunk(&tiles, size, 3);

        assert_eq!(chunk.tiles[0], 0b0101_0101);
        assert_eq!(chunk.tiles[2], 0b0000_0101);
        assert_eq!(chunk.tiles[63], 0);
    }

    #[test]
    fn input_carries_sequence_direction_and_fire() {
        let bytes = client_input(Some(protocol::Direction::Right as i32), true);

        let command = input(&bytes).unwrap();

        assert_eq!(command.sequence, 41);
        assert_eq!(command.seen_tick, 300);
        assert_eq!(command.input.direction, Some(Direction::Right));
        assert!(command.input.fire);
    }

    #[test]
    fn input_tells_up_from_no_direction() {
        let up = input(&client_input(Some(protocol::Direction::Up as i32), false)).unwrap();
        let none = input(&client_input(None, false)).unwrap();

        assert_eq!(up.input.direction, Some(Direction::Up));
        assert_eq!(none.input.direction, None);
    }

    #[test]
    fn input_with_unknown_direction_is_rejected() {
        assert!(input(&client_input(Some(9), false)).is_none());
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(input(&[0xff, 0xff, 0xff]).is_none());
        assert!(input(&[]).is_none());
    }
}
