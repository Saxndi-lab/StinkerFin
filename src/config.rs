//! Settings and the saved sign-in, stored per Windows user.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::APP_NAME;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub hardware_decoding: bool,
    pub hdr_output: bool,
    pub audio_passthrough: bool,
    pub audio_exclusive: bool,
    pub autoplay_next: bool,
    /// Streaming limit in bits per second, chosen in the player and kept for the
    /// next video. 0 plays the original file.
    pub max_bitrate: i64,
    pub volume: f64,
    pub subtitle_scale: f32,
    pub discord: bool,
    /// The user's own key for omdbapi.com, which has Rotten Tomatoes scores.
    pub omdb_key: String,
    /// The user's own Discord application, which gives the status its name.
    pub discord_app_id: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            hardware_decoding: true,
            hdr_output: true,
            audio_passthrough: false,
            audio_exclusive: false,
            autoplay_next: true,
            max_bitrate: 0,
            volume: 100.0,
            subtitle_scale: 1.0,
            discord: false,
            discord_app_id: String::new(),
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
    if let Some(dir) = std::env::var_os("TIDEFIN_DATA_DIR") {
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
        let mut cfg: Config = std::fs::read(data_dir().join("config.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        if cfg.device_id.is_empty() {
            cfg.device_id = random_id();
            cfg.save();
        }
        cfg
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
