use std::collections::HashMap;

use lru::LruCache;
use lustrum_model::{Location, Project, Tool};

use super::price::StoredPrice;

const MOST_IDS: usize = 16_384;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Model(String),
    Descriptor(String),
    Tool(u32, Tool),
    Location(u32, Location),
    Project(u32, Project),
    Session { agent_type: String, id: String },
    Thread { session_id: i64, id: String },
    Turn { thread_id: i64, id: String },
}

#[derive(Debug)]
pub struct Caches {
    ids: LruCache<Key, i64>,
    pub prices: HashMap<i64, Vec<StoredPrice>>,
}

impl Default for Caches {
    fn default() -> Self {
        Self {
            ids: LruCache::unbounded(),
            prices: HashMap::new(),
        }
    }
}

impl Caches {
    pub fn id(&mut self, key: &Key) -> Option<i64> {
        self.ids.get(key).copied()
    }

    pub fn remember(&mut self, key: Key, id: i64) {
        self.ids.put(key, id);
        if self.ids.len() > MOST_IDS {
            self.ids.pop_lru();
        }
    }
}
