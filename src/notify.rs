//! Tells the user, through Windows, that something they requested can be watched.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::api::Item;
use crate::seerr::{Asked, Kind, Seerr, Stage};
use crate::tasks::{Load, spawn};

/// Seerr itself looks for new titles in Jellyfin every five minutes.
const LOOK_EVERY: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub title: String,
    pub text: String,
}

impl Notice {
    pub fn example() -> Self {
        Self { title: "Your movie is ready".into(), text: "This is what it looks like when a request can be watched.".into() }
    }
}

/// What came of a look at the requests.
struct News {
    /// The numbers of those that aren't there yet.
    awaited: Vec<i64>,
    ready: Vec<(Notice, Option<Item>)>,
}

#[derive(Default)]
pub struct Watcher {
    news: Load<News>,
    looked: Option<Instant>,
    /// Whose requests those in `news` are.
    of: String,
    clicked: Arc<Mutex<Option<Item>>>,
}

impl Watcher {
    /// Looks at the requests now and then. `awaited` holds the open ones from the last look, also
    /// of an earlier start, and `of` whose they are. Returns whether they have changed, and what
    /// to say in the app where Windows can't.
    pub fn tick(&mut self, ctx: &egui::Context, seerr: &Arc<Seerr>, of: &str, awaited: &mut Awaited) -> (bool, Option<String>) {
        if awaited.of != of {
            *awaited = Awaited { of: of.to_owned(), requests: vec![] };
            self.looked = None;
        }
        if self.looked.is_none_or(|at| at.elapsed() > LOOK_EVERY) && !self.news.is_loading() {
            self.looked = Some(Instant::now());
            self.of = of.to_owned();
            let (seerr, before) = (seerr.clone(), awaited.requests.clone());
            self.news.reload(ctx, move || look(&seerr, &before));
            // Wakes the app up when nothing else does.
            ctx.request_repaint_after(LOOK_EVERY + Duration::from_secs(1));
        }
        if !self.news.poll() || self.of != of {
            return (false, None);
        }
        // Without an answer, the next look tries again.
        let Some(news) = self.news.value.take() else { return (false, None) };
        let changed = news.awaited != awaited.requests;
        awaited.requests = news.awaited;
        let mut unseen = None;
        for (notice, item) in news.ready {
            if cfg!(windows) {
                self.show(ctx, notice, item);
            } else {
                unseen = Some(notice.title);
            }
        }
        (changed, unseen)
    }

    /// Something was requested, so the next look is due.
    pub fn look_soon(&mut self) {
        self.looked = None;
    }

    pub fn show(&self, ctx: &egui::Context, notice: Notice, item: Option<Item>) {
        let (ctx, clicked) = (ctx.clone(), self.clicked.clone());
        spawn(move || {
            let on_click = move || {
                *clicked.lock().unwrap() = item.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                ctx.request_repaint();
            };
            if let Err(e) = system::show(&notice, on_click) {
                eprintln!("No notification: {e}");
            }
        });
    }

    /// What the user clicked on in a notification.
    pub fn clicked(&self) -> Option<Item> {
        self.clicked.lock().unwrap().take()
    }
}

/// The requests that weren't there yet when the app last looked.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Awaited {
    /// The server and the user.
    of: String,
    requests: Vec<i64>,
}

fn look(seerr: &Seerr, before: &[i64]) -> Result<News, String> {
    let (mut awaited, ready) = sort(seerr.asked()?, before);
    let ready = ready.into_iter().filter_map(|asked| {
        let Ok(title) = seerr.details(asked.kind, asked.tmdb_id) else {
            // A title without a name can't be told about, so the next look tries again.
            awaited.push(asked.id);
            return None;
        };
        let item = asked.library_id.clone().map(|id| Item {
            id,
            name: title.name().to_owned(),
            kind: if asked.kind == Kind::Tv { "Series" } else { "Movie" }.into(),
            ..Default::default()
        });
        Some((words(title.name(), &asked), item))
    });
    let ready = ready.collect();
    awaited.sort_unstable();
    Ok(News { awaited, ready })
}

/// Which requests are still open, and which of those from before are there now.
fn sort(all: Vec<Asked>, before: &[i64]) -> (Vec<i64>, Vec<Asked>) {
    let (ready, open): (Vec<_>, Vec<_>) = all.into_iter().partition(|a| a.stage == Stage::Ready);
    let mut awaited: Vec<i64> = open.iter().map(|a| a.id).collect();
    awaited.sort_unstable();
    (awaited, ready.into_iter().filter(|a| before.contains(&a.id)).collect())
}

fn words(name: &str, asked: &Asked) -> Notice {
    let quality = if asked.is4k { " in 4K" } else { "" };
    let seasons: Vec<String> = asked.seasons.iter().map(i64::to_string).collect();
    let what = match seasons.as_slice() {
        [] => String::new(),
        [one] => format!(", season {one}"),
        [first @ .., last] => format!(", seasons {} and {last}", first.join(", ")),
    };
    let verb = if seasons.len() > 1 { "are" } else { "is" };
    Notice { title: format!("{name}{what} {verb} ready"), text: format!("You can watch your request{quality} in {} now.", crate::APP_NAME) }
}

#[cfg(windows)]
pub mod system {
    use std::sync::Mutex;

    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::core::HSTRING;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteTreeW, RegSetKeyValueW};

    use super::Notice;

    /// What Windows files the notifications under. The uninstaller knows it too.
    const ID: &str = "StinkerFin";
    const CLASS: &str = r"Software\Classes\AppUserModelId\StinkerFin";
    /// Made by Windows, for the switches in its settings.
    const SWITCHES: &str = r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\StinkerFin";

    /// Those that can still be clicked. Windows calls nobody once they are gone.
    static SHOWN: Mutex<Vec<ToastNotification>> = Mutex::new(vec![]);

    pub fn show(notice: &Notice, on_click: impl Fn() + Send + 'static) -> Result<(), String> {
        register()?;
        let shown = || -> windows::core::Result<()> {
            let xml = XmlDocument::new()?;
            xml.LoadXml(&HSTRING::from(xml_for(notice)))?;
            let toast = ToastNotification::CreateToastNotification(&xml)?;
            toast.Activated(&TypedEventHandler::new(move |_, _| {
                on_click();
                Ok(())
            }))?;
            ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(ID))?.Show(&toast)?;
            let mut all = SHOWN.lock().unwrap();
            all.push(toast);
            let old = all.len().saturating_sub(20);
            all.drain(..old);
            Ok(())
        };
        shown().map_err(|e| e.to_string())
    }

    /// Takes away the notifications that are still listed, and what is noted about them.
    pub fn forget() {
        let _ = ToastNotificationManager::History().and_then(|h| h.ClearWithId(&HSTRING::from(ID)));
        for key in [CLASS, SWITCHES] {
            // SAFETY: The text ends with a zero.
            unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(key).as_ptr()) };
        }
    }

    fn xml_for(notice: &Notice) -> String {
        format!(
            r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
            super::escape(&notice.title),
            super::escape(&notice.text)
        )
    }

    /// The name and the picture that Windows shows with the notifications.
    fn register() -> Result<(), String> {
        let picture = crate::config::data_dir().join("icon.png");
        if !picture.exists() {
            let _ = std::fs::create_dir_all(crate::config::data_dir());
            std::fs::write(&picture, include_bytes!("../assets/icon.png")).map_err(|e| e.to_string())?;
        }
        for (name, value) in [("DisplayName", crate::APP_NAME), ("IconUri", &*picture.to_string_lossy())] {
            let value = wide(value);
            // SAFETY: All texts end with a zero, and the size is that of the last one in bytes.
            let error = unsafe {
                let size = size_of_val(value.as_slice()) as u32;
                RegSetKeyValueW(HKEY_CURRENT_USER, wide(CLASS).as_ptr(), wide(name).as_ptr(), REG_SZ, value.as_ptr().cast(), size)
            };
            if error != 0 {
                return Err(format!("Windows didn't take the app's name (error {error})."));
            }
        }
        Ok(())
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }
}

#[cfg(not(windows))]
mod system {
    pub fn show(_: &super::Notice, _: impl Fn() + Send + 'static) -> Result<(), String> {
        Err("only on Windows".into())
    }
}

#[cfg(any(windows, test))]
fn escape(text: &str) -> String {
    // Control characters aren't allowed in XML at all.
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(id: i64, stage: Stage, seasons: &[i64]) -> Asked {
        Asked { id, kind: Kind::Movie, tmdb_id: id, is4k: false, stage, seasons: seasons.to_vec(), library_id: None }
    }

    #[test]
    fn only_requests_seen_open_before_are_told_about() {
        let all = vec![asked(3, Stage::Ready, &[]), asked(2, Stage::Downloading, &[]), asked(1, Stage::Ready, &[]), asked(9, Stage::Pending, &[])];
        let (awaited, ready) = sort(all, &[1, 2, 7]);
        assert_eq!(awaited, [2, 9]);
        assert_eq!(ready.iter().map(|a| a.id).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn notices_name_the_seasons() {
        let title = |seasons: &[i64]| words("Dune", &asked(1, Stage::Ready, seasons)).title;
        assert_eq!(title(&[]), "Dune is ready");
        assert_eq!(title(&[2]), "Dune, season 2 is ready");
        assert_eq!(title(&[1, 2, 3]), "Dune, seasons 1, 2 and 3 are ready");
        assert_eq!(escape("Tom & \"J\" <x>\u{1}"), "Tom &amp; &quot;J&quot; &lt;x&gt;");
    }
}
