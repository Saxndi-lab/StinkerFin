pub mod browse;
pub mod detail;
pub mod login;
pub mod settings;
pub mod theme;
pub mod widgets;

use std::sync::Arc;

use crate::api::{Client, Item};
use crate::config::Settings;
use crate::images::Images;

/// What a page asks the app to do. Pages never change app state themselves.
pub enum Action {
    Open(Item),
    /// `None` resumes where the user stopped.
    Play(Item, Option<f64>),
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
    pub actions: Vec<Action>,
}
