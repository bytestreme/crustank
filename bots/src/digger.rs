use std::collections::VecDeque;

use crustank_bombers::{Blast, Bomb, FIRST_KIT, Item, Kit, Upgrade};
use crustank_core::Map;
use crustank_pilot::{Decision, sapper::Sapper, yard::Yard};
use crustank_protocol::{self as protocol, Body, Input, ServerMessage, server_message::Kind};

use crate::{
    feed::{direction, unpack},
    mind::{Mind, input},
    net::BomberPilot,
};

const REMEMBERED: usize = 64;

pub enum Brain {
    Planner(Box<Sapper>),
    Net(Box<BomberPilot>),
}

pub struct Digger {
    yard: Yard,
    chunk_tiles: i32,
    score: u32,
    brain: Brain,
    unconfirmed: VecDeque<(u32, Decision)>,
}

impl Digger {
    pub fn new(brain: Brain) -> Self {
        Self {
            yard: Yard::new(0, Map::empty(2)),
            chunk_tiles: 1,
            score: 0,
            brain,
            unconfirmed: VecDeque::new(),
        }
    }

    fn confirm(&mut self, ack: u32) {
        self.unconfirmed.retain(|&(sequence, _)| sequence > ack);
    }

    fn place(&mut self, body: &Body) {
        let (x, y) = (body.x as i32, body.y as i32);
        self.yard.place(body.id, x, y, direction(body.direction()));
    }

    fn equip(&mut self, kit: Option<protocol::Kit>) {
        if let Some(kit) = kit {
            self.yard.kit = Kit {
                bombs: kit.bombs,
                range: kit.range as i32,
                speed: kit.speed as i32,
            };
        } else if !self.is_alive() {
            self.yard.kit = FIRST_KIT;
        }
    }

    fn notice(
        &mut self,
        bombs: &[protocol::Bomb],
        blasts: &[protocol::Blast],
        items: &[protocol::Item],
    ) {
        for one in bombs {
            self.yard.bombs.insert(one.id, bomb(one));
        }
        for one in blasts {
            self.yard.blasts.insert(one.id, blast(one));
        }
        for one in items {
            self.yard.items.insert(one.id, item(one));
        }
    }
}

impl Mind for Digger {
    fn name(&self) -> &'static str {
        match self.brain {
            Brain::Planner(_) => "hunter",
            Brain::Net(_) => "neural",
        }
    }

    fn hear(&mut self, message: ServerMessage) {
        match message.kind {
            Some(Kind::Welcome(welcome)) => {
                self.yard = Yard::new(welcome.id, Map::empty(welcome.field_tiles as i32));
                self.chunk_tiles = welcome.chunk_tiles as i32;
            }
            Some(Kind::Delta(delta)) => {
                self.yard.tick = u64::from(delta.tick);
                self.confirm(delta.ack);
                for id in &delta.gone_bodies {
                    self.yard.bombers.remove(id);
                }
                for body in &delta.bodies {
                    self.place(body);
                }
                self.equip(delta.kit);
                for id in &delta.gone_things {
                    self.yard.bombs.remove(id);
                    self.yard.blasts.remove(id);
                    self.yard.items.remove(id);
                }
                self.notice(&delta.bombs, &delta.blasts, &delta.items);
                for chunk in &delta.chunks {
                    unpack(&mut self.yard.map, self.chunk_tiles, chunk);
                }
            }
            Some(Kind::Snapshot(snapshot)) => {
                if u64::from(snapshot.tick) <= self.yard.tick {
                    return;
                }
                self.yard.tick = u64::from(snapshot.tick);
                self.confirm(snapshot.ack);
                self.yard.bombers.clear();
                for body in &snapshot.bodies {
                    self.place(body);
                }
                self.equip(snapshot.kit);
                self.yard.bombs.clear();
                self.yard.blasts.clear();
                self.yard.items.clear();
                self.notice(&snapshot.bombs, &snapshot.blasts, &snapshot.items);
            }
            Some(Kind::Walls(walls)) => {
                for chunk in &walls.chunks {
                    unpack(&mut self.yard.map, self.chunk_tiles, chunk);
                }
            }
            Some(Kind::Leaderboard(board)) => {
                self.score = board.own.map_or(self.score, |place| place.score);
            }
            Some(Kind::Pong(_) | Kind::Status(_)) | None => {}
        }
    }

    fn act(&mut self, sequence: u32) -> Input {
        let sent = self.unconfirmed.iter().map(|&(_, decision)| decision);
        let decision = match &mut self.brain {
            Brain::Planner(planner) => planner.decide(&self.yard, sent),
            Brain::Net(pilot) => pilot.decide(&self.yard, sent),
        };
        if self.unconfirmed.len() == REMEMBERED {
            self.unconfirmed.pop_front();
        }
        self.unconfirmed.push_back((sequence, decision));
        input(decision, sequence)
    }

    fn score(&self) -> u32 {
        self.score
    }

    fn is_alive(&self) -> bool {
        self.yard.bombers.contains_key(&self.yard.me)
    }
}

fn bomb(bomb: &protocol::Bomb) -> Bomb {
    Bomb {
        id: bomb.id,
        owner: bomb.owner,
        cell: (bomb.cell_x as i32, bomb.cell_y as i32),
        range: bomb.range as i32,
        explodes_at: u64::from(bomb.explodes_at),
    }
}

fn blast(blast: &protocol::Blast) -> Blast {
    let arms = [blast.up, blast.down, blast.left, blast.right];
    Blast {
        id: blast.id,
        owner: 0,
        cell: (blast.cell_x as i32, blast.cell_y as i32),
        arms: arms.map(|arm| arm as i32),
        ends_at: u64::from(blast.ends_at),
    }
}

fn item(item: &protocol::Item) -> Item {
    Item {
        id: item.id,
        cell: (item.cell_x as i32, item.cell_y as i32),
        upgrade: match item.upgrade() {
            protocol::Upgrade::Bomb => Upgrade::Bomb,
            protocol::Upgrade::Range => Upgrade::Range,
            protocol::Upgrade::Speed => Upgrade::Speed,
        },
    }
}

#[cfg(test)]
mod tests {
    use crustank_core::Tile;
    use crustank_protocol::{Chunk, Delta, Snapshot, Welcome};

    use super::*;

    const ME: u32 = 7;

    fn hear(digger: &mut Digger, kind: Kind) {
        digger.hear(ServerMessage { kind: Some(kind) });
    }

    fn body(x: u32) -> Body {
        Body {
            id: ME,
            x,
            y: 0,
            direction: 3,
        }
    }

    fn welcomed() -> Digger {
        let mut digger = Digger::new(Brain::Planner(Box::new(Sapper::new(1))));
        let welcome = Welcome {
            id: ME,
            field_tiles: 32,
            chunk_tiles: 16,
            ..Welcome::default()
        };
        hear(&mut digger, Kind::Welcome(welcome));
        digger
    }

    #[test]
    fn deltas_add_up_to_what_is_around() {
        let mut digger = welcomed();
        let mut tiles = vec![0; 64];
        tiles[0] = 0b0101_0000;
        tiles[4] = 0b0101_0000;
        let first = Delta {
            tick: 10,
            bodies: vec![body(0)],
            kit: Some(protocol::Kit {
                bombs: 2,
                range: 3,
                speed: 4,
            }),
            bombs: vec![protocol::Bomb {
                id: 5,
                cell_x: 4,
                cell_y: 1,
                range: 6,
                explodes_at: 70,
                owner: 2,
            }],
            items: vec![protocol::Item {
                id: 6,
                cell_x: 2,
                cell_y: 0,
                upgrade: 2,
            }],
            chunks: vec![Chunk { index: 0, tiles }],
            ..Delta::default()
        };
        hear(&mut digger, Kind::Delta(first));

        let own = digger.yard.own().unwrap();
        assert_eq!((own.x, own.kit.bombs, own.kit.speed), (0, 2, 4));
        assert_eq!(digger.yard.bombs[&5].range, 6);
        assert_eq!(digger.yard.items[&6].upgrade, Upgrade::Speed);
        assert_eq!(digger.yard.map.cell(1, 0), Some(Tile::Brick));

        let second = Delta {
            tick: 11,
            gone_bodies: vec![ME],
            gone_things: vec![5, 6],
            blasts: vec![protocol::Blast {
                id: 8,
                cell_x: 4,
                cell_y: 1,
                left: 2,
                ends_at: 26,
                ..protocol::Blast::default()
            }],
            ..Delta::default()
        };
        hear(&mut digger, Kind::Delta(second));

        assert!(!digger.is_alive());
        assert_eq!(digger.yard.kit, FIRST_KIT);
        assert!(digger.yard.bombs.is_empty() && digger.yard.items.is_empty());
        assert!(digger.yard.blasts[&8].covers((2, 1)));
    }

    #[test]
    fn snapshot_replaces_everything_and_an_old_one_is_ignored() {
        let mut digger = welcomed();
        let snapshot = |tick, x| Snapshot {
            tick,
            bodies: vec![body(x)],
            ..Snapshot::default()
        };
        hear(&mut digger, Kind::Snapshot(snapshot(20, 32)));
        hear(&mut digger, Kind::Snapshot(snapshot(19, 64)));

        assert_eq!(digger.yard.own().unwrap().x, 32);
    }

    #[test]
    fn confirmed_commands_are_forgotten() {
        let mut digger = welcomed();
        for sequence in 1..=5 {
            digger.act(sequence);
        }

        let delta = Delta {
            tick: 3,
            ack: 3,
            ..Delta::default()
        };
        hear(&mut digger, Kind::Delta(delta));
        assert_eq!(digger.unconfirmed.len(), 2);

        hear(&mut digger, Kind::Delta(Delta::default()));
        assert_eq!(digger.unconfirmed.len(), 2);
    }
}
