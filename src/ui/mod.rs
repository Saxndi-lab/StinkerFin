pub mod browse;
pub mod detail;
pub mod login;
pub mod person;
pub mod settings;
pub mod theme;
pub mod widgets;

use std::sync::Arc;

use crate::api::{Client, Item, TrackChoice};
use crate::config::Settings;
use crate::discord::Status;
use crate::images::Images;

/// What a page asks the app to do. Pages never change app state themselves.
#[allow(clippy::large_enum_variant)] // Made a few times per click, never stored.
pub enum Action {
    /// The item may also be a person.
    Open(Item),
    /// `None` resumes where the user stopped.
    Play(Item, Option<f64>, TrackChoice),
    Favorite(String, bool),
    Played(String, bool),
    SaveSettings,
    SignOut,
}

/// Shared by all pages while they draw.
pub struct Cx<'a> {
    pub client: &'a Arc<Client>,
    pub images: &'a mut Images,
    pub settings: &'a mut Settings,
    pub discord: Status,
    pub actions: Vec<Action>,
}
