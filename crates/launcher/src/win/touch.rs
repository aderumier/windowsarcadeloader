//! Touch surfaces on Windows: not read yet.

use std::sync::{Arc, Mutex};

pub struct Touches(Arc<Mutex<Vec<(u16, u16)>>>);

impl Touches {
    pub fn get(&self) -> Vec<(u16, u16)> {
        self.0.lock().map(|t| t.clone()).unwrap_or_default()
    }
}

/// The touch surface's kind (true: a touchscreen), none without one.
pub fn surface() -> Option<bool> {
    None
}

pub fn start() -> Touches {
    Touches(Arc::new(Mutex::new(Vec::new())))
}
