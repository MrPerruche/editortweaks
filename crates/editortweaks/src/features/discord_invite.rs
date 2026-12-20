//! The invite to the mod's Discord server, at the very top of its settings: a row whose only item
//! is a button opening the invite in the player's browser. Not a feature itself: `settings_menu`
//! lists it above the settings.

use super::settings_list;
use crate::game::kismet;
use crate::game::property_reflection::{List, Value};
use crate::prelude::*;

/// Never expires (checked 2026-12-20). Released builds keep it: don't delete it on Discord.
const INVITE: &str = "https://discord.gg/DqNBFMzXh7";

/// The row's button: a list of one item that never shows chosen, so each click opens the invite.
struct JoinButton;

impl List for JoinButton {
    fn items(&self) -> Vec<String> {
        vec!["Join".to_owned()]
    }

    /// None (past the items).
    fn chosen(&self) -> usize {
        1
    }

    fn choose(&self, _index: usize) -> bool {
        match kismet::launch_url(INVITE) {
            Ok(()) => log!("Discord invite opened"),
            Err(reason) => log!("Discord invite not opened: {reason}"),
        }
        true
    }
}

/// The section with the invite's row. After engine init.
pub fn section() -> Result<settings_list::Section, String> {
    let row = settings_list::row(
        "DiscordInvite",
        "Editor Tweaks Discord server",
        "Opens the invite to the mod's Discord server in your browser.",
        Value::List(&JoinButton),
    )?;
    Ok(("Discord", vec![row]))
}
