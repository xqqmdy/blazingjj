use std::str::FromStr;

use ratatui::crossterm::event::KeyCode;
use ratatui::crossterm::event::KeyEvent;
use ratatui::crossterm::event::KeyModifiers;

use super::Binding;
use super::Context;
use super::Section;
use super::Shortcut;
use super::config::KeybindsConfig;
use super::keybinds_store::KeybindsStore;
use crate::env::keybinds_config;
use crate::make_bindings;
use crate::set_keybinds;
use crate::update_keybinds;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiffViewEvent {
    ToggleFullscreen,
    ChangeContext(isize),
}

/// Diff controls shared by the Log and Files tabs.
#[derive(Debug)]
pub struct DiffViewKeybinds {
    keys: KeybindsStore<DiffViewEvent>,
}

impl Default for DiffViewKeybinds {
    fn default() -> Self {
        let mut keys = KeybindsStore::default();
        set_keybinds!(
            keys,
            DiffViewEvent::ToggleFullscreen => "=",
            DiffViewEvent::ChangeContext(-1) => "{",
            DiffViewEvent::ChangeContext(1) => "}",
        );
        Self { keys }
    }
}

impl DiffViewKeybinds {
    pub fn new() -> Self {
        Self::from_config(keybinds_config())
    }

    pub(super) fn from_config(config: Option<&KeybindsConfig>) -> Self {
        let mut keybinds = Self::default();
        if let Some(config) = config.and_then(|config| config.diff_view.as_ref()) {
            update_keybinds!(
                keybinds.keys,
                DiffViewEvent::ToggleFullscreen => config.toggle_fullscreen,
                DiffViewEvent::ChangeContext(-1) => config.decrease_context,
                DiffViewEvent::ChangeContext(1) => config.increase_context,
            );
        }
        keybinds
    }

    pub fn match_event(&self, mut event: KeyEvent) -> Option<DiffViewEvent> {
        self.keys.match_event(event).or_else(|| {
            // Some terminals report Shift alongside an already shifted brace.
            if event.modifiers == KeyModifiers::SHIFT
                && matches!(event.code, KeyCode::Char('{' | '}'))
            {
                event.modifiers = KeyModifiers::NONE;
                self.keys.match_event(event)
            } else {
                None
            }
        })
    }

    pub fn bindings(&self) -> Vec<Binding> {
        make_bindings!(
            self.keys, Self::default().keys, Context::DiffView,
            DiffViewEvent::ToggleFullscreen => "toggle-fullscreen", Some(Section::DetailsPanel), "toggle fullscreen diff",
            DiffViewEvent::ChangeContext(-1) => "decrease-context", Some(Section::DetailsPanel), "show one fewer line of diff context",
            DiffViewEvent::ChangeContext(1) => "increase-context", Some(Section::DetailsPanel), "show one more line of diff context",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_binding_can_be_replaced_or_disabled() {
        let equal = KeyEvent::from(KeyCode::Char('='));
        let f6 = KeyEvent::from(KeyCode::F(6));
        let config =
            |keys| toml::from_str(&format!("diff-view.toggle-fullscreen = {keys}")).unwrap();

        let fullscreen = Some(DiffViewEvent::ToggleFullscreen);
        assert_eq!(DiffViewKeybinds::default().match_event(equal), fullscreen);
        let rebound = DiffViewKeybinds::from_config(Some(&config(r#"["f6", "z"]"#)));
        assert_eq!(rebound.match_event(f6), fullscreen);
        assert_eq!(rebound.match_event(equal), None);
        assert_eq!(rebound.bindings()[0].keys_text(), "F6/z");

        let disabled = DiffViewKeybinds::from_config(Some(&config("false")));
        assert_eq!(disabled.match_event(equal), None);
        assert_eq!(disabled.bindings()[0].keys_text(), "[disabled]");
    }

    #[test]
    fn braces_work_with_or_without_a_reported_shift() {
        let keys = DiffViewKeybinds::default();
        for (brace, step) in [('{', -1), ('}', 1)] {
            for modifiers in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
                let key = KeyEvent::new(KeyCode::Char(brace), modifiers);
                assert_eq!(
                    keys.match_event(key),
                    Some(DiffViewEvent::ChangeContext(step))
                );
            }
        }
    }

    #[test]
    fn both_context_bindings_are_configurable() {
        let config = toml::from_str(
            "diff-view.decrease-context = false\ndiff-view.increase-context = \"f6\"",
        )
        .unwrap();
        let keys = DiffViewKeybinds::from_config(Some(&config));
        for brace in ['{', '}'] {
            assert_eq!(keys.match_event(KeyEvent::from(KeyCode::Char(brace))), None);
        }
        assert_eq!(
            keys.match_event(KeyEvent::from(KeyCode::F(6))),
            Some(DiffViewEvent::ChangeContext(1))
        );
        let bindings = keys.bindings();
        assert_eq!(bindings[1].keys_text(), "[disabled]");
        assert_eq!(bindings[2].keys_text(), "F6");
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
