use std::str::FromStr;

use ratatui::crossterm::event::KeyEvent;

use super::Binding;
use super::Context;
use super::Section;
use super::Shortcut;
use super::config::KeybindsConfig;
use super::keybinds_store::KeybindsStore;
use crate::env::keybinds_config;
use crate::make_bindings;
use crate::set_keybinds;

/// A binding shared by the Log and Files tabs.
#[derive(Debug)]
pub struct DiffViewKeybinds {
    toggle_fullscreen: KeybindsStore<()>,
}

impl Default for DiffViewKeybinds {
    fn default() -> Self {
        let mut toggle_fullscreen = KeybindsStore::default();
        set_keybinds!(toggle_fullscreen, () => "=");
        Self { toggle_fullscreen }
    }
}

impl DiffViewKeybinds {
    pub fn new() -> Self {
        Self::from_config(keybinds_config())
    }

    pub(super) fn from_config(config: Option<&KeybindsConfig>) -> Self {
        let mut keybinds = Self::default();
        if let Some(toggle) = config
            .and_then(|config| config.diff_view.as_ref())
            .and_then(|config| config.toggle_fullscreen.as_ref())
        {
            keybinds
                .toggle_fullscreen
                .replace_action_from_config((), toggle);
        }
        keybinds
    }

    pub fn toggles_fullscreen(&self, event: KeyEvent) -> bool {
        self.toggle_fullscreen.match_event(event).is_some()
    }

    pub fn bindings(&self) -> Vec<Binding> {
        make_bindings!(
            self.toggle_fullscreen, Self::default().toggle_fullscreen, Context::DiffView,
            () => "toggle-fullscreen", Some(Section::DetailsPanel), "toggle fullscreen diff",
        )
    }
}

#[cfg(test)]
mod tests {
    use ratatui::crossterm::event::KeyCode;

    use super::*;

    #[test]
    fn fullscreen_binding_can_be_replaced_or_disabled() {
        let equal = KeyEvent::from(KeyCode::Char('='));
        let f6 = KeyEvent::from(KeyCode::F(6));
        let config =
            |keys| toml::from_str(&format!("diff-view.toggle-fullscreen = {keys}")).unwrap();

        assert!(DiffViewKeybinds::default().toggles_fullscreen(equal));
        let rebound = DiffViewKeybinds::from_config(Some(&config(r#"["f6", "z"]"#)));
        assert!(rebound.toggles_fullscreen(f6));
        assert!(!rebound.toggles_fullscreen(equal));
        assert_eq!(rebound.bindings()[0].keys_text(), "F6/z");

        let disabled = DiffViewKeybinds::from_config(Some(&config("false")));
        assert!(!disabled.toggles_fullscreen(equal));
        assert_eq!(disabled.bindings()[0].keys_text(), "[disabled]");
    }

    #[test]
    fn conflicts_are_visible_only_where_the_diff_view_is_live() {
        for context in [
            Context::Global,
            Context::DetailsPanel,
            Context::LogTab,
            Context::FilesTab,
        ] {
            assert!(context.shares_keys_with(Context::DiffView));
            assert!(Context::DiffView.shares_keys_with(context));
        }
        for context in [
            Context::BookmarksTab,
            Context::EvologTab,
            Context::OpLogTab,
            Context::Popup,
        ] {
            assert!(!context.shares_keys_with(Context::DiffView));
            assert!(!Context::DiffView.shares_keys_with(context));
        }
    }
}
