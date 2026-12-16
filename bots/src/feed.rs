use std::collections::BTreeMap;

use crustank_core::{BULLET_SPEED, Direction, Map, RELOAD_TICKS, Tile};
use crustank_pilot::sight::{Sight, Spot};
use crustank_protocol::{self as protocol, Chunk, ServerMessage, server_message::Kind};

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
                for tank in delta.tanks {
                    let spot = Spot {
                        x: tank.x as i32,
                        y: tank.y as i32,
                        direction: direction(tank.direction()),
                    };
                    self.sight.place(tank.id, spot);
                }
                for id in delta.gone_tanks {
                    self.sight.forget(id);
                }
                for chunk in delta.chunks {
                    self.unpack(&chunk);
                }
                for bullet in self.bullets.values_mut() {
                    *bullet = bullet.ahead(BULLET_SPEED * passed);
                }
                for id in delta.gone_bullets {
                    self.bullets.remove(&id);
                }
                for bullet in delta.bullets {
                    let spot = Spot {
                        x: bullet.x as i32,
                        y: bullet.y as i32,
                        direction: direction(bullet.direction()),
                    };
                    self.bullets.insert(bullet.id, spot);
                }
                self.sight.bullets = self.bullets.values().copied().collect();
                if self.sight.own().is_none() {
                    self.ready_at = 0;
                }
                self.sight.reload = self.ready_at.saturating_sub(delta.tick);
            }
            Some(Kind::Leaderboard(board)) => {
                self.score = board.own.map_or(self.score, |place| place.score);
            }
            None => {}
        }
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
    use crustank_protocol::{Bullet, Delta, Place, Tank, Welcome};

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
        })));
        feed
    }

    #[test]
    fn tanks_appear_move_and_leave() {
        let mut feed = welcomed();
        let tank = |x| Tank {
            id: 5,
            x,
            y: 8,
            direction: protocol::Direction::Left as i32,
        };

        feed.apply(message(Kind::Delta(Delta {
            tick: 1,
            tanks: vec![tank(40)],
            ..Default::default()
        })));
        feed.apply(message(Kind::Delta(Delta {
            tick: 2,
            tanks: vec![tank(38)],
            ..Default::default()
        })));
        let seen = feed.sight.own();
        feed.apply(message(Kind::Delta(Delta {
            tick: 3,
            gone_tanks: vec![5],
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
            gone_bullets: vec![3],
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
            let tank = Tank {
                id: 5,
                x: 8,
                y: 8,
                direction: 0,
            };
            message(Kind::Delta(Delta {
                tick,
                tanks: if alive { vec![tank] } else { Vec::new() },
                gone_tanks: if alive { Vec::new() } else { vec![5] },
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
            }),
        })));

        assert_eq!(feed.score, 7);
    }
}
