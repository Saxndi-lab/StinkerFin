//! Which generation of graphics card there is, because NVIDIA's features need different ones.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

/// What a card is, as far as is known yet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Card {
    Looking,
    /// None from NVIDIA, or it can't be asked.
    Other,
    /// The version of what it can calculate: 7.5 is RTX 20 (and GTX 16), 8.6 is RTX 30, 8.9 is
    /// RTX 40 and 12.0 is RTX 50.
    Nvidia(i32, i32),
}

impl Card {
    /// NVIDIA's own frame generation only runs on RTX 40 and later.
    pub fn needs_rife(self) -> bool {
        matches!(self, Self::Nvidia(major, minor) if (major, minor) < (8, 9))
    }

    /// Whether there are NVIDIA's models for noisy video, which start with RTX 30.
    pub fn cleans(self) -> bool {
        !matches!(self, Self::Nvidia(..8, _))
    }
}

static CARD: OnceLock<Card> = OnceLock::new();

/// Looks in the background the first time, because waking the card up takes a moment.
pub fn card() -> Card {
    static ASKED: AtomicBool = AtomicBool::new(false);
    if let Some(card) = CARD.get() {
        return *card;
    }
    if !ASKED.swap(true, Ordering::Relaxed) {
        crate::tasks::spawn(|| {
            let _ = CARD.set(look());
        });
    }
    Card::Looking
}

fn look() -> Card {
    // For testing.
    let forced = std::env::var("STINKERFIN_CARD").ok();
    if let Some((major, minor)) = forced.as_deref().and_then(|v| v.split_once('.')) {
        return Card::Nvidia(major.parse().unwrap_or(0), minor.parse().unwrap_or(0));
    }
    // SAFETY: the types are those in NVIDIA's cuda.h.
    unsafe { ask() }.unwrap_or(Card::Other)
}

unsafe fn ask() -> Option<Card> {
    use std::ffi::{c_int, c_uint};
    const MAJOR: c_int = 75;
    const MINOR: c_int = 76;
    // SAFETY: up to the caller. The library is part of the driver.
    unsafe {
        let lib = libloading::Library::new(if cfg!(windows) { "nvcuda.dll" } else { "libcuda.so.1" }).ok()?;
        let init = lib.get::<unsafe extern "system" fn(c_uint) -> c_int>(b"cuInit\0").ok()?;
        let get = lib.get::<unsafe extern "system" fn(*mut c_int, c_int) -> c_int>(b"cuDeviceGet\0").ok()?;
        let attribute = lib
            .get::<unsafe extern "system" fn(*mut c_int, c_int, c_int) -> c_int>(b"cuDeviceGetAttribute\0")
            .ok()?;
        let (mut device, mut major, mut minor) = (0, 0, 0);
        let found = init(0) == 0
            && get(&mut device, 0) == 0
            && attribute(&mut major, MAJOR, device) == 0
            && attribute(&mut minor, MINOR, device) == 0;
        // Stays loaded, because the driver doesn't expect to be thrown out.
        std::mem::forget(lib);
        found.then_some(Card::Nvidia(major, minor))
    }
}

#[cfg(test)]
mod tests {
    use super::Card;

    #[test]
    fn older_cards_get_what_they_can_do() {
        let of = |major, minor| (Card::Nvidia(major, minor).needs_rife(), Card::Nvidia(major, minor).cleans());
        assert_eq!(of(7, 5), (true, false)); // RTX 20
        assert_eq!(of(8, 6), (true, true)); // RTX 30
        assert_eq!(of(8, 9), (false, true)); // RTX 40
        assert_eq!(of(12, 0), (false, true)); // RTX 50
        assert!(!Card::Other.needs_rife() && !Card::Looking.needs_rife());
    }
}
