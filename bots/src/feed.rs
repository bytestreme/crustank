use std::collections::BTreeMap;

use crustank_core::{Direction, Map, Tile};
use crustank_pilot::sight::{Sight, Spot};
use crustank_protocol::{self as protocol, Chunk, ServerMessage, server_message::Kind};
use crustank_tanks::{BULLET_SPEED, RELOAD_TICKS};

pub struct Feed {
    pub sight: Sight,
    pub score: u32,
    chunk_tiles: i32,
    bullets: BTreeMap<u32, Spot>,
    ready_at: u32,
}

impl Feed {
    pub fn new() -> Self {
        Self {
            sight: Sight::new(0, Map::empty(2)),
            score: 0,
            chunk_tiles: 1,
            bullets: BTreeMap::new(),
            ready_at: 0,
        }
    }

    pub fn sent(&mut self, fire: bool) {
        if fire && self.sight.reload == 0 && self.sight.own().is_some() {
            self.ready_at = self.sight.tick + RELOAD_TICKS as u32;
            self.sight.reload = RELOAD_TICKS as u32;
        }
    }

    pub fn apply(&mut self, message: ServerMessage) {
        match message.kind {
            Some(Kind::Welcome(welcome)) => {
                *self = Self {
                    sight: Sight::new(welcome.id, Map::empty(welcome.field_tiles as i32)),
                    chunk_tiles: welcome.chunk_tiles as i32,
                    ..Self::new()
                };
            }
            Some(Kind::Delta(delta)) => {
                let passed = delta.tick.saturating_sub(self.sight.tick) as i32;
                self.sight.tick = delta.tick;
                for tank in delta.bodies {
                    self.sight
                        .place(tank.id, spot(tank.x, tank.y, tank.direction()));
                }
                for id in delta.gone_bodies {
                    self.sight.forget(id);
                }
                for chunk in delta.chunks {
                    self.unpack(&chunk);
                }
                for bullet in self.bullets.values_mut() {
                    *bullet = bullet.ahead(BULLET_SPEED * passed);
                }
                for id in delta.gone_things {
                    self.bullets.remove(&id);
                }
                for bullet in delta.bullets {
                    self.bullets
                        .insert(bullet.id, spot(bullet.x, bullet.y, bullet.direction()));
                }
                self.settle();
            }
            Some(Kind::Snapshot(snapshot)) => {
                if snapshot.tick <= self.sight.tick {
                    return;
                }
                self.sight.tick = snapshot.tick;
                let gone: Vec<u32> = self
                    .sight
                    .tanks
                    .keys()
                    .copied()
                    .filter(|&id| snapshot.bodies.iter().all(|tank| tank.id != id))
                    .collect();
                for id in gone {
                    self.sight.forget(id);
                }
                for tank in &snapshot.bodies {
                    self.sight
                        .place(tank.id, spot(tank.x, tank.y, tank.direction()));
                }
                self.bullets = snapshot
                    .bullets
                    .iter()
                    .map(|bullet| (bullet.id, spot(bullet.x, bullet.y, bullet.direction())))
                    .collect();
                self.settle();
            }
            Some(Kind::Walls(walls)) => {
                for chunk in walls.chunks {
                    self.unpack(&chunk);
                }
            }
            Some(Kind::Leaderboard(board)) => {
                self.score = board.own.map_or(self.score, |place| place.score);
            }
            Some(Kind::Pong(_) | Kind::Status(_)) | None => {}
        }
    }

    fn settle(&mut self) {
        self.sight.bullets = self.bullets.values().copied().collect();
        if self.sight.own().is_none() {
            self.ready_at = 0;
        }
        self.sight.reload = self.ready_at.saturating_sub(self.sight.tick);
    }

    fn unpack(&mut self, chunk: &Chunk) {
        let size = self.sight.map.size;
        let per_side = (size + self.chunk_tiles - 1) / self.chunk_tiles;
        let first_column = chunk.index as i32 % per_side * self.chunk_tiles;
        let first_row = chunk.index as i32 / per_side * self.chunk_tiles;

        for cell in 0..self.chunk_tiles * self.chunk_tiles {
            let column = first_column + cell % self.chunk_tiles;
            let row = first_row + cell / self.chunk_tiles;
            if column < size && row < size {
                let byte = chunk.tiles.get((cell / 4) as usize).copied().unwrap_or(0);
                let tile = match byte >> (cell % 4 * 2) & 3 {
                    1 => Tile::Brick,
                    2 => Tile::Concrete,
                    _ => Tile::Empty,
                };
                self.sight.map.tiles[(row * size + column) as usize] = tile;
            }
        }
    }
}

fn spot(x: u32, y: u32, way: protocol::Direction) -> Spot {
    Spot {
        x: x as i32,
        y: y as i32,
        direction: direction(way),
    }
}

pub fn direction(direction: protocol::Direction) -> Direction {
    match direction {
        protocol::Direction::Up => Direction::Up,
        protocol::Direction::Down => Direction::Down,
        protocol::Direction::Left => Direction::Left,
        protocol::Direction::Right => Direction::Right,
    }
}

pub fn wire_direction(direction: Direction) -> protocol::Direction {
    match direction {
        Direction::Up => protocol::Direction::Up,
        Direction::Down => protocol::Direction::Down,
        Direction::Left => protocol::Direction::Left,
        Direction::Right => protocol::Direction::Right,
    }
}

#[cfg(test)]
mod tests {
    use crustank_protocol::{Body, Bullet, Delta, Place, Snapshot, Walls, Welcome};

    use super::*;

    fn message(kind: Kind) -> ServerMessage {
        ServerMessage { kind: Some(kind) }
    }

    fn welcomed() -> Feed {
        let mut feed = Feed::new();
        feed.apply(message(Kind::Welcome(Welcome {
            protocol: protocol::VERSION,
            id: 5,
            field_tiles: 32,
            view_tiles: 26,
            chunk_tiles: 16,
            ..Welcome::default()
        })));
        feed
    }

    #[test]
    fn tanks_appear_move_and_leave() {
        let mut feed = welcomed();
        let tank = |x| Body {
            id: 5,
            x,
            y: 8,
            direction: protocol::Direction::Left as i32,
        };

        feed.apply(message(Kind::Delta(Delta {
            tick: 1,
            bodies: vec![tank(40)],
            ..Default::default()
        })));
        feed.apply(message(Kind::Delta(Delta {
            tick: 2,
            bodies: vec![tank(38)],
            ..Default::default()
        })));
        let seen = feed.sight.own();
        feed.apply(message(Kind::Delta(Delta {
            tick: 3,
            gone_bodies: vec![5],
            ..Default::default()
        })));

        let expected = Spot {
            x: 38,
            y: 8,
            direction: Direction::Left,
        };
        assert_eq!(seen, Some(expected));
        assert_eq!(feed.sight.own(), None);
        assert_eq!(feed.sight.tick, 3);
    }

    fn snapshot(tick: u32, tanks: &[(u32, u32)], bullets: &[u32]) -> ServerMessage {
        let direction = protocol::Direction::Left as i32;
        message(Kind::Snapshot(Snapshot {
            tick,
            bodies: tanks
                .iter()
                .map(|&(id, x)| Body {
                    id,
                    x,
                    y: 8,
                    direction,
                })
                .collect(),
            bullets: bullets
                .iter()
                .map(|&id| Bullet {
                    id,
                    x: 100,
                    y: 60,
                    direction,
                })
                .collect(),
            ..Snapshot::default()
        }))
    }

    #[test]
    fn snapshot_replaces_everything_seen_before() {
        let mut feed = welcomed();
        feed.apply(snapshot(10, &[(5, 40), (6, 80)], &[1, 2]));

        feed.apply(snapshot(12, &[(5, 38)], &[2]));

        assert_eq!(feed.sight.own().unwrap().x, 38);
        assert_eq!(feed.sight.tanks.len(), 1);
        assert_eq!(feed.sight.bullets.len(), 1);
    }

    #[test]
    fn late_snapshot_is_ignored() {
        let mut feed = welcomed();
        feed.apply(snapshot(12, &[(5, 38)], &[]));

        feed.apply(snapshot(11, &[(5, 40)], &[]));

        assert_eq!(feed.sight.own().unwrap().x, 38);
        assert_eq!(feed.sight.tick, 12);
    }

    #[test]
    fn standing_enemy_stays_idle_through_snapshots() {
        let mut feed = welcomed();
        feed.apply(snapshot(10, &[(5, 40), (6, 80)], &[]));

        feed.apply(snapshot(40, &[(5, 38), (6, 80)], &[]));

        assert_eq!(feed.sight.idle(6), 30);
        assert_eq!(feed.sight.idle(5), 0);
    }

    #[test]
    fn walls_come_apart_from_snapshots() {
        let mut feed = welcomed();

        feed.apply(message(Kind::Walls(Walls {
            chunks: vec![Chunk {
                index: 0,
                tiles: vec![0b0110; 64],
            }],
        })));

        assert_eq!(feed.sight.map.tiles[0], Tile::Concrete);
        assert_eq!(feed.sight.map.tiles[1], Tile::Brick);
    }

    #[test]
    fn bullet_flies_on_its_own_until_it_is_gone() {
        let mut feed = welcomed();
        let spot = |x| Spot {
            x,
            y: 60,
            direction: Direction::Left,
        };

        feed.apply(message(Kind::Delta(Delta {
            tick: 10,
            bullets: vec![Bullet {
                id: 3,
                x: 100,
                y: 60,
                direction: protocol::Direction::Left as i32,
            }],
            ..Default::default()
        })));
        let appeared = feed.sight.bullets.clone();
        feed.apply(message(Kind::Delta(Delta {
            tick: 12,
            ..Default::default()
        })));
        let flying = feed.sight.bullets.clone();
        feed.apply(message(Kind::Delta(Delta {
            tick: 13,
            gone_things: vec![3],
            ..Default::default()
        })));

        assert_eq!(appeared, [spot(100)]);
        assert_eq!(flying, [spot(100 - 2 * BULLET_SPEED)]);
        assert!(feed.sight.bullets.is_empty());
    }

    #[test]
    fn reload_counts_down_after_a_shot_and_resets_with_a_new_tank() {
        let mut feed = welcomed();
        let at = |tick, alive: bool| {
            let tank = Body {
                id: 5,
                x: 8,
                y: 8,
                direction: 0,
            };
            message(Kind::Delta(Delta {
                tick,
                bodies: if alive { vec![tank] } else { Vec::new() },
                gone_bodies: if alive { Vec::new() } else { vec![5] },
                ..Default::default()
            }))
        };
        let reload = RELOAD_TICKS as u32;

        feed.apply(at(20, true));
        feed.sent(false);
        assert_eq!(feed.sight.reload, 0);
        feed.sent(true);
        feed.apply(at(24, true));
        assert_eq!(feed.sight.reload, reload - 4);
        feed.sent(true);
        feed.apply(at(25, true));
        assert_eq!(feed.sight.reload, reload - 5);
        feed.apply(at(26, false));
        feed.apply(at(27, true));
        assert_eq!(feed.sight.reload, 0);
    }

    #[test]
    fn chunk_lands_in_its_place() {
        let mut feed = welcomed();
        let mut tiles = vec![0; 64];
        tiles[0] = 0b1001;

        feed.apply(message(Kind::Delta(Delta {
            chunks: vec![Chunk { index: 3, tiles }],
            ..Default::default()
        })));

        assert_eq!(feed.sight.map.tiles[16 * 32 + 16], Tile::Brick);
        assert_eq!(feed.sight.map.tiles[16 * 32 + 17], Tile::Concrete);
        assert_eq!(feed.sight.map.tiles[16 * 32 + 18], Tile::Empty);
    }

    #[test]
    fn own_score_is_taken_from_the_leaderboard() {
        let mut feed = welcomed();

        feed.apply(message(Kind::Leaderboard(protocol::Leaderboard {
            players: 2,
            top: Vec::new(),
            own: Some(Place {
                place: 2,
                id: 5,
                score: 7,
                ..Place::default()
            }),
            ..Default::default()
        })));

        assert_eq!(feed.score, 7);
    }
}
