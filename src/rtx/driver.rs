//! Keeps the NVIDIA driver's RTX HDR for games away from the app's window. When it is on
//! for all programs, the driver takes the app for a game and changes the colours of its
//! pages. The driver keeps such choices in a profile for each program, which this one
//! gets as well. Videos get their HDR in another way, see `player::rtx_menu`.

use std::sync::OnceLock;

/// What the driver does with the app's window.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GameHdr {
    /// There is no NVIDIA driver, or it doesn't have this.
    Missing,
    Off,
    /// It was on, and stays away from the next start on.
    SwitchedOff,
}

static FOUND: OnceLock<Result<GameHdr, String>> = OnceLock::new();

/// What `keep_game_hdr_off` came to, once it has run.
pub fn game_hdr() -> Option<&'static Result<GameHdr, String>> {
    FOUND.get()
}

/// Switches it off for this app if it is on. Other programs keep what they have.
pub fn keep_game_hdr_off() -> Result<GameHdr, String> {
    FOUND.get_or_init(check).clone()
}

#[cfg(not(windows))]
fn check() -> Result<GameHdr, String> {
    Ok(GameHdr::Missing)
}

#[cfg(windows)]
fn check() -> Result<GameHdr, String> {
    // SAFETY: the functions and structures are the ones in NVIDIA's nvapi.h.
    let done = unsafe { profile::change(false) };
    done.map_err(|e| {
        format!(
            "NVIDIA's RTX HDR for games is on for StinkerFin and couldn't be switched off ({e}). \
             You can do it in the NVIDIA app under Graphics > Program Settings."
        )
    })
}

/// Takes the app's profile out of the driver, for the uninstaller.
#[cfg(windows)]
pub fn forget_app() -> bool {
    // SAFETY: as above.
    unsafe { profile::change(true) }.is_ok()
}

#[cfg(windows)]
mod profile {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};

    use super::GameHdr;
    use crate::APP_NAME;

    /// "TrueHDR", which the NVIDIA app calls RTX HDR.
    const TRUE_HDR: u32 = 0x00DD_48FB;

    type Handle = *mut c_void;
    type Text = [u16; 2048];

    #[repr(C)]
    struct Profile {
        version: u32,
        name: Text,
        gpu_support: u32,
        predefined: u32,
        apps: u32,
        settings: u32,
    }

    #[repr(C)]
    struct Application {
        version: u32,
        predefined: u32,
        name: Text,
        friendly_name: Text,
        launcher: Text,
        file_in_folder: Text,
        flags: u32,
        command_line: Text,
    }

    /// A number, or up to 4096 bytes with their length in front.
    #[repr(C)]
    struct Value {
        number: u32,
        rest: [u32; 1024],
    }

    #[repr(C)]
    struct Setting {
        version: u32,
        name: Text,
        id: u32,
        kind: u32,
        location: u32,
        current_predefined: u32,
        predefined_valid: u32,
        predefined: Value,
        current: Value,
    }

    /// NVIDIA's version numbers contain the size of the structure.
    const fn version<T>(number: u32) -> u32 {
        size_of::<T>() as u32 | number << 16
    }

    fn text(s: &str) -> Box<Text> {
        let mut all = Box::new([0; 2048]);
        // The last one stays 0.
        for (to, from) in all[..2047].iter_mut().zip(s.encode_utf16()) {
            *to = from;
        }
        all
    }

    /// All of these are plain numbers, for which 0 is fine.
    unsafe fn empty<T>() -> Box<T> {
        unsafe { Box::<T>::new_zeroed().assume_init() }
    }

    fn check(what: &str, status: i32) -> Result<(), String> {
        if status == 0 { Ok(()) } else { Err(format!("{what}: {status}")) }
    }

    /// Switches RTX HDR off for the app, or removes what is known about it.
    pub unsafe fn change(remove: bool) -> Result<GameHdr, String> {
        unsafe {
            let Ok(lib) = Library::load_with_flags("nvapi64.dll", LOAD_LIBRARY_SEARCH_SYSTEM32) else {
                return Ok(GameHdr::Missing);
            };
            let Ok(query) = lib.get::<unsafe extern "C" fn(u32) -> *const c_void>(b"nvapi_QueryInterface\0") else {
                return Ok(GameHdr::Missing);
            };
            macro_rules! function {
                ($id:literal, $($arg:ty),*) => {{
                    let found = query($id);
                    if found.is_null() {
                        return Ok(GameHdr::Missing);
                    }
                    std::mem::transmute::<*const c_void, unsafe extern "C" fn($($arg),*) -> i32>(found)
                }};
            }
            let initialize = function!(0x0150_E828,);
            let unload = function!(0xD22B_DD7E,);
            let create_session = function!(0x0694_D52E, *mut Handle);
            let destroy_session = function!(0xDAD9_CFF8, Handle);
            let load_settings = function!(0x375D_BD6B, Handle);
            let save_settings = function!(0xFCBC_7E14, Handle);
            let global_profile = function!(0x617B_FF9F, Handle, *mut Handle);
            let find_application = function!(0xEEE5_66B2, Handle, *const Text, *mut Handle, *mut Application);
            let find_profile = function!(0x7E4A_9A0B, Handle, *const Text, *mut Handle);
            let create_profile = function!(0xCC17_6068, Handle, *mut Profile, *mut Handle);
            let create_application = function!(0x4347_A9DE, Handle, Handle, *mut Application);
            let delete_profile = function!(0x1709_3206, Handle, Handle);
            let get_setting = function!(0x73BF_8338, Handle, Handle, u32, *mut Setting);
            let set_setting = function!(0x577D_D202, Handle, Handle, *mut Setting);

            // Without a card from NVIDIA, this fails.
            if initialize() != 0 {
                return Ok(GameHdr::Missing);
            }
            let mut session = null_mut();
            if create_session(&mut session) != 0 {
                unload();
                return Ok(GameHdr::Missing);
            }
            let switch = || {
                if load_settings(session) != 0 {
                    return Ok(GameHdr::Missing);
                }
                if remove {
                    let mut own = null_mut();
                    if find_profile(session, &*text(APP_NAME), &mut own) == 0 {
                        check("removing", delete_profile(session, own))?;
                        check("saving", save_settings(session))?;
                    }
                    return Ok(GameHdr::Off);
                }
                let path = std::env::current_exe().unwrap_or_default();
                let mut app = empty::<Application>();
                app.version = version::<Application>(4);
                let mut own = null_mut();
                let known = find_application(session, &*text(&path.to_string_lossy()), &mut own, &mut *app) == 0;
                let mut profile = own;
                if !known && global_profile(session, &mut profile) != 0 {
                    return Ok(GameHdr::Missing);
                }
                // This includes what the app's profile takes over from the one for all programs.
                let mut setting = empty::<Setting>();
                setting.version = version::<Setting>(1);
                if get_setting(session, profile, TRUE_HDR, &mut *setting) != 0 || setting.current.number == 0 {
                    return Ok(GameHdr::Off);
                }
                if !known {
                    let name = text(APP_NAME);
                    if find_profile(session, &*name, &mut own) != 0 {
                        let mut new = empty::<Profile>();
                        (new.version, new.name) = (version::<Profile>(1), *name);
                        check("profile", create_profile(session, &mut *new, &mut own))?;
                    }
                    let file = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
                    let mut app = empty::<Application>();
                    (app.version, app.name) = (version::<Application>(4), *text(&file));
                    app.friendly_name = *text(APP_NAME);
                    check("program", create_application(session, own, &mut *app))?;
                }
                let mut setting = empty::<Setting>();
                // Kind 0 is a number, and that number stays 0 for off.
                (setting.version, setting.id) = (version::<Setting>(1), TRUE_HDR);
                check("setting", set_setting(session, own, &mut *setting))?;
                check("saving", save_settings(session))?;
                Ok(GameHdr::SwitchedOff)
            };
            let done = switch();
            destroy_session(session);
            unload();
            done
        }
    }

    #[test]
    fn structures_have_nvidias_sizes() {
        assert_eq!(version::<Profile>(1), 0x1_1014);
        assert_eq!(version::<Application>(4), 0x4_500C);
        assert_eq!(version::<Setting>(1), 0x1_3020);
    }
}
