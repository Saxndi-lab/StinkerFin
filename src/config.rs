//! Settings and the saved sign-in, stored per Windows user.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::notify::Awaited;

use crate::APP_NAME;

/// What the banner at the top of the home page shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Banner {
    /// Something from the library that the user hasn't seen.
    #[default]
    Suggestion,
    Continue,
    Off,
}

/// How the titles of a row on the home page and under "Discover" are laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum RowStyle {
    /// One line that scrolls sideways.
    #[default]
    Line,
    /// The same with wide pictures.
    WideLine,
    Grid,
    List,
}

/// How a library, or another list with a page of its own, is laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ListStyle {
    #[default]
    Grid,
    /// A grid of wide pictures.
    Wide,
    /// Nothing but posters, close to each other.
    Wall,
    /// One below the other, with what they are about.
    List,
    /// One large poster with its neighbours on both sides.
    Carousel,
}

impl ListStyle {
    /// Whether it says what the titles are about.
    pub fn has_text(self) -> bool {
        matches!(self, Self::List | Self::Carousel)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CardSize {
    Small,
    #[default]
    Medium,
    Large,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Background {
    #[default]
    Midnight,
    Black,
    Graphite,
    Ocean,
}

/// A row of the home page, by the id that `ui::browse` gives it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HomeRow {
    pub id: String,
    pub shown: bool,
}

/// How the app looks, set from the home page.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub banner: Banner,
    /// Whether the banner goes on to the next suggestion by itself.
    pub banner_turns: bool,
    /// Whether a title to request shows what it is about while the mouse rests on it.
    pub glances: bool,
    /// In the user's order. Rows that aren't listed come after these.
    pub rows: Vec<HomeRow>,
    pub card_size: CardSize,
    pub rows_as: RowStyle,
    pub lists_as: ListStyle,
    /// How many titles are side by side where they are a list, in rows and in whole lists. With 0
    /// it goes by the width of the window.
    pub rows_columns: usize,
    pub lists_columns: usize,
    /// How many lines such a row has until "Show all".
    pub rows_lines: usize,
    pub accent: [u8; 3],
    pub background: Background,
    /// Makes `Background::Black` black all over, for screens whose black pixels are off.
    pub oled: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            banner: Banner::default(),
            banner_turns: true,
            glances: true,
            rows: vec![],
            card_size: CardSize::default(),
            rows_as: RowStyle::default(),
            lists_as: ListStyle::default(),
            rows_columns: 0,
            lists_columns: 0,
            rows_lines: 3,
            accent: [157, 123, 255],
            background: Background::default(),
            oled: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub look: Look,
    /// How far a turn of the mouse wheel goes, compared to the usual.
    pub scroll_speed: f32,
    /// The episodes the user took out of "Next up", because Jellyfin has no way to do that.
    pub not_next: Vec<NotNext>,
    pub hardware_decoding: bool,
    pub hdr_output: bool,
    /// How many frames there are for each one of the video. This and what follows is chosen in
    /// the player, for all makes of graphics cards.
    pub rtx_frames: u32,
    /// From 0 for the fastest to 2 for the best frames.
    pub rtx_model: u32,
    /// Has RIFE make the frames, also where NVIDIA could.
    pub rtx_rife: bool,
    pub rtx_hdr: bool,
    /// Keeps the driver's HDR for games away from the app's pages.
    pub no_game_hdr: bool,
    /// Shows the original and the new frame rate over the picture.
    pub rtx_rates: bool,
    /// Whether to start in couch mode.
    pub couch: bool,
    pub audio_passthrough: bool,
    pub audio_exclusive: bool,
    pub autoplay_next: bool,
    /// Streaming limit in bits per second, chosen in the player and kept for the
    /// next video. 0 plays the original file.
    pub max_bitrate: i64,
    pub volume: f64,
    pub subtitle_scale: f32,
    /// To search subtitles in, with three letters.
    pub subtitle_language: String,
    pub discord: bool,
    pub check_updates: bool,
    /// Where downloaded videos go. Empty for the app's own folder.
    pub download_folder: String,
    /// Lets the app see the releases while the repository is private.
    #[serde(with = "secret_text")]
    pub update_token: String,
    pub seerr_address: String,
    /// Gives full control over the Seerr server, so it is encrypted like the sign-in.
    #[serde(with = "secret_text")]
    pub seerr_key: String,
    /// Whether Windows says when a request can be watched.
    pub tell_ready: bool,
    pub awaited: Awaited,
    /// The user's own key for omdbapi.com, which has Rotten Tomatoes scores.
    pub omdb_key: String,
}

/// An episode that isn't wanted in "Next up", and whose list that is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotNext {
    pub user: String,
    pub episode: String,
}

/// More than anyone removes by hand. The oldest are long watched or forgotten by then.
const MOST_NOT_NEXT: usize = 500;

impl Settings {
    /// Whether the user left this episode in "Next up".
    pub fn is_next(&self, user: &str, episode: &str) -> bool {
        !self.not_next.iter().any(|n| n.episode == episode && n.user == user)
    }

    /// How many episodes this user took out of "Next up".
    pub fn count_not_next(&self, user: &str) -> usize {
        self.not_next.iter().filter(|n| n.user == user).count()
    }

    pub fn restore_next(&mut self, user: &str) {
        self.not_next.retain(|n| n.user != user);
    }

    pub fn remove_from_next(&mut self, user: &str, episode: &str) {
        if self.is_next(user, episode) {
            self.not_next.push(NotNext { user: user.to_owned(), episode: episode.to_owned() });
            let extra = self.not_next.len().saturating_sub(MOST_NOT_NEXT);
            self.not_next.drain(..extra);
        }
    }

    pub fn has_seerr(&self) -> bool {
        !self.seerr_address.trim().is_empty() && !self.seerr_key.trim().is_empty()
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            look: Look::default(),
            scroll_speed: 1.0,
            not_next: vec![],
            hardware_decoding: true,
            hdr_output: true,
            rtx_frames: 1,
            rtx_model: 1,
            rtx_rife: false,
            rtx_hdr: false,
            no_game_hdr: true,
            rtx_rates: false,
            couch: false,
            audio_passthrough: false,
            audio_exclusive: false,
            autoplay_next: true,
            max_bitrate: 0,
            volume: 100.0,
            subtitle_scale: 1.0,
            subtitle_language: "eng".into(),
            discord: false,
            check_updates: true,
            download_folder: String::new(),
            update_token: String::new(),
            seerr_address: String::new(),
            tell_ready: true,
            awaited: Awaited::default(),
            seerr_key: String::new(),
            omdb_key: String::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub server: String,
    pub server_name: String,
    pub user_id: String,
    pub user_name: String,
    /// The access token, encrypted for the current Windows user.
    token: String,
    /// Which device the server knows this sign-in by, if it isn't the one in `Config`.
    device_id: String,
}

impl Session {
    pub fn new(
        device_id: &str,
        server: &str,
        server_name: &str,
        user_id: &str,
        user_name: &str,
        token: &str,
    ) -> Self {
        Self {
            server: server.into(),
            server_name: server_name.into(),
            user_id: user_id.into(),
            user_name: user_name.into(),
            token: to_hex(&secret::protect(token.as_bytes()).unwrap_or_default()),
            device_id: device_id.into(),
        }
    }

    pub fn token(&self) -> Option<String> {
        let plain = secret::unprotect(&from_hex(&self.token)?)?;
        String::from_utf8(plain).ok().filter(|t| !t.is_empty())
    }

    /// Whether both are the same user of the same server.
    fn is(&self, other: &Self) -> bool {
        self.server == other.server && self.user_id == other.user_id
    }
}

/// The Seerr server that goes with a Jellyfin server, while another one is in use.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct KeptSeerr {
    server: String,
    address: String,
    #[serde(with = "secret_text")]
    key: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub device_id: String,
    pub settings: Settings,
    /// The account in use.
    pub session: Option<Session>,
    /// More accounts, on this or other servers, that stay signed in.
    pub others: Vec<Session>,
    seerrs: Vec<KeptSeerr>,
}

pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("STINKERFIN_DATA_DIR") {
        return dir.into();
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    base.join(APP_NAME)
}

impl Config {
    pub fn load() -> Self {
        let mut cfg = std::fs::read(data_dir().join("config.json")).map(|b| Self::read(&b)).unwrap_or_default();
        if cfg.device_id.is_empty() {
            cfg.device_id = random_id();
            cfg.save();
        }
        cfg
    }

    /// Leaves out settings that another version of the app wrote in another way, so they
    /// don't cost the others and the sign-in.
    fn read(json: &[u8]) -> Self {
        if let Ok(cfg) = serde_json::from_slice(json) {
            return cfg;
        }
        let mut all: serde_json::Value = serde_json::from_slice(json).unwrap_or_default();
        if let Some(settings) = all.get_mut("settings").and_then(|s| s.as_object_mut()) {
            settings.retain(|name, value| {
                let alone = serde_json::json!({ name: value });
                serde_json::from_value::<Settings>(alone).is_ok()
            });
        }
        serde_json::from_value(all).unwrap_or_default()
    }

    /// The device a session belongs to. Added accounts have their own, because servers may
    /// only keep one sign-in for each device.
    pub fn device<'a>(&'a self, session: &'a Session) -> &'a str {
        if session.device_id.is_empty() { &self.device_id } else { &session.device_id }
    }

    /// For the next account that signs in.
    pub fn next_device(&self) -> String {
        if self.session.is_none() && self.others.is_empty() { self.device_id.clone() } else { random_id() }
    }

    /// Makes `session` the one in use and keeps the one before it. Returns an earlier sign-in
    /// of the same account, which isn't needed any more.
    pub fn use_session(&mut self, session: Session) -> Option<Session> {
        if let Some(before) = self.session.take() {
            if before.server != session.server {
                self.keep_seerr(&before.server);
            }
            self.others.push(before);
        }
        if let Some(n) = self.seerrs.iter().position(|s| s.server == session.server) {
            let kept = self.seerrs.remove(n);
            (self.settings.seerr_address, self.settings.seerr_key) = (kept.address, kept.key);
        }
        let same = self.others.iter().position(|s| s.is(&session));
        let old = same.map(|n| self.others.remove(n)).filter(|old| old.token != session.token);
        self.session = Some(session);
        old
    }

    /// Takes the account in use off the list.
    pub fn forget_session(&mut self) -> Option<Session> {
        let session = self.session.take()?;
        if !self.others.is_empty() {
            self.keep_seerr(&session.server);
        }
        Some(session)
    }

    fn keep_seerr(&mut self, server: &str) {
        let s = &mut self.settings;
        let (address, key) = (std::mem::take(&mut s.seerr_address), std::mem::take(&mut s.seerr_key));
        self.seerrs.retain(|s| s.server != server);
        self.seerrs.push(KeptSeerr { server: server.into(), address, key });
    }

    pub fn save(&self) {
        let dir = data_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let _ = write_safely(&dir.join("config.json"), &json);
        }
    }
}

/// Writes then renames, so a crash can't leave a half-written file. Without waiting for the
/// disk in between, a power cut could leave an empty one.
pub fn write_safely(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(tmp, path)
}

fn random_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    // RandomState is seeded from the operating system's random source.
    (0..2)
        .map(|_| {
            let h = std::collections::hash_map::RandomState::new().build_hasher();
            format!("{:016x}", h.finish())
        })
        .collect()
}

fn to_hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// Saves a text encrypted for the current Windows user.
mod secret_text {
    use serde::{Deserialize, Deserializer, Serializer};

    use super::{from_hex, secret, to_hex};

    pub fn serialize<S: Serializer>(text: &str, s: S) -> Result<S::Ok, S::Error> {
        let secret = if text.is_empty() { vec![] } else { secret::protect(text.as_bytes()).unwrap_or_default() };
        s.serialize_str(&to_hex(&secret))
    }

    /// Unreadable text, such as from another account, counts as not set.
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let hex = String::deserialize(d)?;
        let plain = from_hex(&hex).filter(|b| !b.is_empty()).and_then(|b| secret::unprotect(&b));
        Ok(plain.and_then(|b| String::from_utf8(b).ok()).unwrap_or_default())
    }
}

#[cfg(windows)]
mod secret {
    //! Windows Data Protection API: only this Windows account can decrypt.
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    fn run(input: &[u8], encrypt: bool) -> Option<Vec<u8>> {
        let blob = CRYPT_INTEGER_BLOB { cbData: input.len() as u32, pbData: input.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        let null = std::ptr::null();
        // SAFETY: `blob` describes `input`, which outlives the call; `out` is
        // allocated by Windows, copied, and released with LocalFree.
        unsafe {
            let ok = if encrypt {
                CryptProtectData(&blob, null, null as _, null as _, null as _, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            } else {
                CryptUnprotectData(
                    &blob,
                    std::ptr::null_mut(),
                    null as _,
                    null as _,
                    null as _,
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut out,
                )
            };
            if ok == 0 || out.pbData.is_null() {
                return None;
            }
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as _);
            Some(v)
        }
    }

    pub fn protect(b: &[u8]) -> Option<Vec<u8>> {
        run(b, true)
    }
    pub fn unprotect(b: &[u8]) -> Option<Vec<u8>> {
        run(b, false)
    }
}

#[cfg(not(windows))]
mod secret {
    //! Development builds only: the token is stored as is.
    pub fn protect(b: &[u8]) -> Option<Vec<u8>> {
        Some(b.to_vec())
    }
    pub fn unprotect(b: &[u8]) -> Option<Vec<u8>> {
        Some(b.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_up_leaves_out_what_this_user_removed() {
        let mut settings = Settings::default();
        settings.remove_from_next("me", "a");
        settings.remove_from_next("me", "a");
        settings.remove_from_next("you", "b");
        assert!(!settings.is_next("me", "a") && settings.is_next("you", "a") && settings.is_next("me", "b"));
        assert_eq!(settings.count_not_next("me"), 1);
        settings.restore_next("me");
        assert!(settings.is_next("me", "a") && !settings.is_next("you", "b"));
        for n in 0..=MOST_NOT_NEXT {
            settings.remove_from_next("me", &n.to_string());
        }
        assert!(settings.is_next("me", "0") && !settings.is_next("me", "1"));
    }

    #[test]
    fn one_unreadable_setting_does_not_cost_the_rest() {
        let json = br#"{"device_id": "me", "settings": {"volume": "loud", "omdb_key": "abc", "later": 1}}"#;
        let cfg = Config::read(json);
        assert_eq!((cfg.device_id.as_str(), cfg.settings.omdb_key.as_str()), ("me", "abc"));
        assert_eq!(cfg.settings.volume, Settings::default().volume);
        assert_eq!(Config::read(b"broken").device_id, "");
    }

    #[test]
    fn settings_keep_keys_out_of_sight_and_accept_older_files() {
        let settings = Settings { seerr_key: "abc123".into(), ..Default::default() };
        let json = serde_json::to_string(&settings).unwrap();
        assert!(!json.contains("abc123"));
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), settings);
        let old: Settings = serde_json::from_str(r#"{"volume":40.0}"#).unwrap();
        assert_eq!((old.volume, old.look, old.seerr_key), (40.0, Look::default(), String::new()));
    }

    #[test]
    fn session_token_round_trips() {
        let s = Session::new("d", "http://x", "X", "u", "me", "secret-token");
        assert_eq!(s.token().as_deref(), Some("secret-token"));
    }

    #[test]
    fn accounts_take_turns() {
        let of = |server: &str, user: &str, token: &str| Session::new(token, server, server, user, user, token);
        let names = |c: &Config| -> Vec<String> { c.others.iter().map(|s| s.user_id.clone()).collect() };
        let mut c = Config { device_id: "first".into(), ..Default::default() };
        assert_eq!(c.next_device(), "first");
        assert!(c.use_session(of("home", "ann", "1")).is_none());
        assert_ne!(c.next_device(), "first");
        (c.settings.seerr_address, c.settings.seerr_key) = ("seerr".into(), "key".into());
        // Another user of the same server shares its Seerr, another server doesn't.
        assert!(c.use_session(of("home", "ben", "2")).is_none());
        assert_eq!((names(&c), c.settings.seerr_address.as_str()), (vec!["ann".into()], "seerr"));
        assert!(c.use_session(of("away", "ben", "3")).is_none());
        assert_eq!((names(&c).len(), c.settings.has_seerr()), (2, false));
        // Back again, also after a restart.
        let mut c = Config::read(&serde_json::to_vec(&c).unwrap());
        let ben = c.others[1].clone();
        assert!(c.use_session(ben).is_none());
        assert_eq!((c.settings.seerr_address.as_str(), c.settings.seerr_key.as_str()), ("seerr", "key"));
        assert_eq!(c.session.as_ref().unwrap().token().as_deref(), Some("2"));
        // The Seerr of the first server also waits for its other user, and survives signing out.
        assert!(c.use_session(of("away", "ben", "3")).is_none());
        let ann = c.others.iter().find(|s| s.user_id == "ann").unwrap().clone();
        assert!(c.use_session(ann.clone()).is_none());
        assert_eq!(c.settings.seerr_address, "seerr");
        assert_eq!(c.forget_session().unwrap().user_id, "ann");
        assert!(!c.settings.has_seerr());
        assert!(c.use_session(ann).is_none());
        assert_eq!(c.settings.seerr_address, "seerr");
        // Signing in once more replaces the earlier sign-in.
        assert_eq!(c.use_session(of("home", "ann", "4")).unwrap().token().as_deref(), Some("1"));
        assert_eq!(c.use_session(of("home", "ann", "5")).unwrap().token().as_deref(), Some("4"));
        assert_eq!((names(&c).len(), c.settings.seerr_address.as_str()), (2, "seerr"));
    }

    #[test]
    fn hex_rejects_garbage() {
        assert_eq!(from_hex("0aff"), Some(vec![10, 255]));
        assert_eq!(from_hex("0"), None);
        assert_eq!(from_hex("zz"), None);
        assert_eq!(from_hex("éa"), None);
    }

    #[test]
    fn device_ids_differ() {
        assert_ne!(random_id(), random_id());
        assert_eq!(random_id().len(), 32);
    }
}
