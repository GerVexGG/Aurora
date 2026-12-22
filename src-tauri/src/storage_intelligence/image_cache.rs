use super::{
    files::{Identity, Stamp},
    image_hash::{Fingerprint, VERSION},
};
use std::{
    collections::{HashMap, VecDeque},
    sync::Mutex,
};

struct Bounded<K, V> {
    entries: HashMap<K, V>,
    order: VecDeque<K>,
    bytes: usize,
}
impl<K, V> Default for Bounded<K, V> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
        }
    }
}

#[derive(Default)]
pub(super) struct ImageCache {
    hashes: Mutex<Bounded<Identity, (Stamp, u8, Fingerprint)>>,
    thumbs: Mutex<Bounded<(Stamp, u16), String>>,
}

impl ImageCache {
    pub(super) fn hash(&self, stamp: Stamp) -> Option<Fingerprint> {
        self.hashes
            .lock()
            .ok()?
            .entries
            .get(&stamp.identity)
            .filter(|(cached, version, _)| *cached == stamp && *version == VERSION)
            .map(|(_, _, fingerprint)| *fingerprint)
    }
    pub(super) fn put_hash(&self, stamp: Stamp, value: Fingerprint) {
        if let Ok(mut cache) = self.hashes.lock() {
            let key = stamp.identity;
            if cache.entries.insert(key, (stamp, VERSION, value)).is_none() {
                cache.order.push_back(key);
            }
            if cache.entries.len() > 12_288
                && let Some(key) = cache.order.pop_front()
            {
                cache.entries.remove(&key);
            }
        }
    }
    pub(super) fn hash_count(&self) -> usize {
        self.hashes.lock().map_or(0, |cache| cache.entries.len())
    }
    pub(super) fn thumbnail(&self, stamp: Stamp) -> Option<String> {
        self.thumbs
            .lock()
            .ok()?
            .entries
            .get(&(stamp, VERSION as u16))
            .cloned()
    }
    pub(super) fn put_thumbnail(&self, stamp: Stamp, data: String) {
        if let Ok(mut cache) = self.thumbs.lock() {
            let key = (stamp, VERSION as u16);
            cache.bytes += data.len();
            if let Some(previous) = cache.entries.insert(key, data) {
                cache.bytes -= previous.len();
            } else {
                cache.order.push_back(key);
            }
            while cache.bytes > 6 * 1024 * 1024 || cache.entries.len() > 48 {
                let Some(old) = cache.order.pop_front() else {
                    break;
                };
                if let Some(data) = cache.entries.remove(&old) {
                    cache.bytes -= data.len();
                }
            }
        }
    }
}
