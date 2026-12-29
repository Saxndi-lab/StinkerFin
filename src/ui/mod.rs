pub mod artwork;
pub mod browse;
pub mod cast;
pub mod detail;
pub mod downloads;
pub mod filters;
pub mod facts;
pub mod glance;
pub mod layouts;
pub mod login;
pub mod look;
pub mod news;
pub mod offline;
pub mod person;
pub mod requests;
pub mod settings;
pub mod syncplay;
pub mod theme;
pub mod widgets;

use std::sync::Arc;

use crate::api::{Client, Item, TrackChoice};
use crate::cast::Device;
use crate::config::Settings;
use crate::discord::Status;
use crate::filter::Filter;
use crate::images::Images;
use crate::offline::Offline;
use crate::seerr::{Seerr, Shelf, Title};
use crate::tasks::Load;
use crate::update::Updater;

/// What a page asks the app to do. Pages never change app state themselves.
#[allow(clippy::large_enum_variant)] // Made a few times per click, never stored.
pub enum Action {
    /// The item may also be a person.
    Open(Item),
    /// `None` resumes where the user stopped.
    Play(Item, Option<f64>, TrackChoice),
    /// Opens the page with the pictures there are for a title.
    Artwork(Box<Item>),
    /// A title has a new picture of this kind.
    NewArtwork(&'static str),
    /// Finds the trailer of something in the library, and shows it.
    Trailer(Box<Item>),
    Favorite(String, bool),
    Played(String, bool),
    /// Take this episode out of "Next up".
    NotNext(Item),
    /// Keep every episode of this show on this PC, or only the unwatched ones.
    DownloadShow(String, bool),
    /// Opens the list of what is on this PC.
    ShowOffline,
    /// A title from Seerr, which may not be in the library.
    OpenTitle(Box<Title>),
    /// All of a list from Seerr.
    OpenShelf(Shelf, Filter),
    /// Connect to a device to play on, or leave the current one.
    Cast(Option<Device>),
    /// Watch together: start a group with this name, or join one by its id.
    StartGroup(String),
    JoinGroup(String),
    LeaveGroup,
    /// Open again what the group is watching.
    RejoinPlayback,
    /// Something was requested, so lists of requests are out of date.
    Requested,
    ConnectSeerr,
    ForgetSeerr,
    /// Shows what a notification looks like.
    TryNotice,
    SaveSettings,
    CheckForUpdate,
    /// Download the new version, or install it once it is here.
    Update,
    SignOut,
    /// Sign in with one more account.
    AddAccount,
    /// Go on with another account, or take it off the list, by its place there.
    UseAccount(usize),
    ForgetAccount(usize),
}

/// Shared by all pages while they draw.
pub struct Cx<'a> {
    pub client: &'a Arc<Client>,
    pub offline: &'a Arc<Offline>,
    pub images: &'a mut Images,
    pub settings: &'a mut Settings,
    pub discord: Status,
    pub seerr: &'a Load<Arc<Seerr>>,
    pub updates: &'a Updater,
    pub glance: &'a mut glance::Glance,
    pub facts: &'a mut facts::Facts,
    pub actions: Vec<Action>,
}
