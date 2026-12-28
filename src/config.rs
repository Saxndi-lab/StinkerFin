//! Settings and the saved sign-in, stored per Windows user.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::APP_NAME;
use crate::rtx::{Cleaning, Level, Tuning};

/// What the banner at the top of the home page shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Banner {
    /// Something from the library that the user hasn't seen.
    #[default]
    Suggestion,
    Continue,
    Off,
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
    /// In the user's order. Rows that aren't listed come after these.
    pub rows: Vec<HomeRow>,
    pub card_size: CardSize,
    pub accent: [u8; 3],
    pub background: Background,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            banner: Banner::default(),
            rows: vec![],
            card_size: CardSize::default(),
            accent: [157, 123, 255],
            background: Background::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub look: Look,
    pub hardware_decoding: bool,
    pub hdr_output: bool,
    /// What NVIDIA RTX cards do for the picture, chosen in the player.
    #[serde(deserialize_with = "Level::read")]
    pub rtx_upscaling: Level,
    pub rtx_tuning: Tuning,
    pub rtx_cleaning: Cleaning,
    /// How many frames there are for each one of the video.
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
    /// The user's own key for omdbapi.com, which has Rotten Tomatoes scores.
    pub omdb_key: String,
    /// The user's own Discord application, which gives the status its name.
    pub discord_app_id: String,
}

impl Settings {
    pub fn has_seerr(&self) -> bool {
        !self.seerr_address.trim().is_empty() && !self.seerr_key.trim().is_empty()
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            look: Look::default(),
            hardware_decoding: true,
            hdr_output: true,
            rtx_upscaling: Level::Off,
            rtx_tuning: Tuning::Standard,
            rtx_cleaning: Cleaning::Nothing,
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
            discord_app_id: String::new(),
            seerr_address: String::new(),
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
}

impl Session {
    pub fn new(server: &str, server_name: &str, user_id: &str, user_name: &str, token: &str) -> Self {
        Self {
            server: server.into(),
            server_name: server_name.into(),
            user_id: user_id.into(),
            user_name: user_name.into(),
            token: to_hex(&secret::protect(token.as_bytes()).unwrap_or_default()),
        }
    }

    pub fn token(&self) -> Option<String> {
        let plain = secret::unprotect(&from_hex(&self.token)?)?;
        String::from_utf8(plain).ok().filter(|t| !t.is_empty())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub device_id: String,
    pub settings: Settings,
    pub session: Option<Session>,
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

    pub fn save(&self) {
        let dir = data_dir();
        let _ = std::fs::create_dir_all(&dir);
        // Write then rename, so a crash can't leave a half-written file.
        let tmp = dir.join("config.json.tmp");
        if let Ok(json) = serde_json::to_vec_pretty(self)
            && std::fs::write(&tmp, json).is_ok()
        {
            let _ = std::fs::rename(&tmp, dir.join("config.json"));
        }
    }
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
        let s = Session::new("http://x", "X", "u", "me", "secret-token");
        assert_eq!(s.token().as_deref(), Some("secret-token"));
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
