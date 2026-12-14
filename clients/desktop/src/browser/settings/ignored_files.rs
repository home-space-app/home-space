use iced::{
    Element, Length,
    widget::{Column, row, text_editor, text_editor::Action},
};

use super::{card, para};
use crate::{
    browser::parts,
    icons::Icon,
    sync::{Command, DEFAULT_IGNORE_RULES, IgnoreRules, REQUIRED_IGNORE_RULES},
    theme,
};

const TITLE: &str = "Ignored files";
const ABOUT: &str = "Files and folders that match these rules are not synced, either way. One \
                     rule per line, as in .gitignore: *.bak for a kind of file, node_modules/ \
                     for a folder anywhere, /build for one at the top of a synced folder, and \
                     ! before a rule to sync what an earlier rule leaves out. Files already \
                     synced that a new rule matches stay as they are, here and on the server.";
const FOLLOWING_DEFAULTS: &str =
    "These are the built-in rules. Later versions of Home Space may add to them.";
const OWN_RULES: &str =
    "These are your own rules. Later versions of Home Space will not change them.";
const SAVE: &str = "Save";
const RESTORE_DEFAULTS: &str = "Restore built-in rules";
const SAVED: &str = "Saved. Every synced folder is checked again.";
const UNREADABLE: &str = "Your rules below could not be read, so the built-in rules apply until \
                          you save rules that can be read or restore the built-in ones.";
const EDITOR_PADDING: f32 = 12.0;
const EDITOR_HEIGHT: f32 = 280.0;
const BUTTON_GAP: f32 = 8.0;

#[derive(Debug, Clone)]
pub enum Message {
    Edit(Action),
    Save,
    RestoreDefaults,
}

pub struct State {
    content: text_editor::Content,
    own_rules: Option<String>,
    unreadable: Option<String>,
    error: Option<String>,
    saved: bool,
}

impl State {
    /// `own_rules` are the user's rules, or `None` while they follow the built-in ones;
    /// `unreadable` says why the sync could not read them.
    pub fn new(own_rules: Option<&str>, unreadable: Option<&str>) -> Self {
        let own_rules = own_rules.map(str::to_owned);
        Self {
            content: text_editor::Content::with_text(shown_rules(own_rules.as_deref())),
            own_rules,
            unreadable: unreadable.map(str::to_owned),
            error: None,
            saved: false,
        }
    }

    /// Returns the command that changes the sync engine's rules, when there is one to send.
    pub fn update(&mut self, message: Message) -> Option<Command> {
        match message {
            Message::Edit(action) => {
                if action.is_edit() {
                    self.error = None;
                    self.saved = false;
                }
                self.content.perform(action);
                None
            }
            Message::Save => self.save(),
            Message::RestoreDefaults => {
                self.content = text_editor::Content::with_text(DEFAULT_IGNORE_RULES);
                self.chose(None)
            }
        }
    }

    fn save(&mut self) -> Option<Command> {
        let typed = self.content.text();
        match IgnoreRules::parse(&typed) {
            Ok(_) => self.chose(own_rules_in(&typed)),
            Err(invalid) => {
                self.error = Some(format!("Not saved, {invalid}"));
                None
            }
        }
    }

    fn chose(&mut self, own_rules: Option<String>) -> Option<Command> {
        self.own_rules.clone_from(&own_rules);
        self.unreadable = None;
        self.error = None;
        self.saved = true;
        Some(Command::SetIgnoreRules(own_rules))
    }

    fn is_changed(&self) -> bool {
        !same_rules(&self.content.text(), shown_rules(self.own_rules.as_deref()))
    }

    pub fn view(&self) -> Element<'_, Message> {
        let source = if self.own_rules.is_some() {
            OWN_RULES
        } else {
            FOLLOWING_DEFAULTS
        };
        let editor = text_editor(&self.content)
            .on_action(Message::Edit)
            .font(theme::MONO)
            .size(theme::TEXT_SIZE)
            .padding(EDITOR_PADDING)
            .height(EDITOR_HEIGHT);
        let mut body = Column::new();
        if let Some(problem) = &self.unreadable {
            body = body.push(parts::alert_error(
                Icon::Error,
                format!("{UNREADABLE} ({problem})"),
                None,
            ));
        }
        body = body
            .push(para(ABOUT))
            .push(para(format!(
                "Partial downloads ({REQUIRED_IGNORE_RULES}) are always left out."
            )))
            .push(editor)
            .push(para(source));
        if let Some(error) = &self.error {
            body = body.push(parts::alert_error(Icon::Error, error.as_str(), None));
        } else if self.saved {
            body = body.push(parts::alert_info(Icon::Check, SAVED, None));
        }
        let buttons = row![
            parts::primary(None, SAVE, self.is_changed().then_some(Message::Save)),
            parts::outlined(
                None,
                RESTORE_DEFAULTS,
                self.own_rules.is_some().then_some(Message::RestoreDefaults)
            ),
        ]
        .spacing(BUTTON_GAP);
        card(TITLE, body.push(buttons).width(Length::Fill))
    }
}

fn shown_rules(own_rules: Option<&str>) -> &str {
    own_rules.unwrap_or(DEFAULT_IGNORE_RULES)
}

fn own_rules_in(typed: &str) -> Option<String> {
    (!same_rules(typed, DEFAULT_IGNORE_RULES)).then(|| typed.to_owned())
}

fn same_rules(a: &str, b: &str) -> bool {
    a.trim_end() == b.trim_end()
}

#[cfg(test)]
mod tests {
    use iced::widget::text_editor::Edit;

    use super::*;

    fn type_in(state: &mut State, typed: &str) -> Option<Command> {
        typed
            .chars()
            .map(|character| state.update(Message::Edit(Action::Edit(Edit::Insert(character)))))
            .last()
            .flatten()
    }

    fn sent_rules(command: Option<Command>) -> Option<Option<String>> {
        match command {
            Some(Command::SetIgnoreRules(rules)) => Some(rules),
            _ => None,
        }
    }

    #[test]
    fn a_user_without_own_rules_sees_the_built_in_ones() {
        let state = State::new(None, None);
        assert_eq!(
            state.content.text().trim_end(),
            DEFAULT_IGNORE_RULES.trim_end()
        );
        assert!(!state.is_changed());
        let mut ui = iced_test::simulator(state.view());
        assert!(ui.find(FOLLOWING_DEFAULTS).is_ok());
    }

    #[test]
    fn a_user_with_own_rules_sees_them() {
        let state = State::new(Some("*.bak\n"), None);
        assert_eq!(state.content.text().trim_end(), "*.bak");
        let mut ui = iced_test::simulator(state.view());
        assert!(ui.find(OWN_RULES).is_ok());
    }

    #[test]
    fn typing_is_not_sent_until_saved() {
        let mut state = State::new(Some(""), None);
        assert!(type_in(&mut state, "*.bak").is_none());
        assert!(state.is_changed());
    }

    #[test]
    fn saved_rules_become_the_users_own() {
        let mut state = State::new(Some(""), None);
        type_in(&mut state, "*.bak");

        let sent = sent_rules(state.update(Message::Save));

        assert_eq!(sent, Some(Some("*.bak".to_owned())));
        assert!(!state.is_changed());
        assert!(state.saved);
    }

    #[test]
    fn saving_the_built_in_rules_unchanged_keeps_following_them() {
        let mut state = State::new(None, None);
        assert_eq!(sent_rules(state.update(Message::Save)), Some(None));
        assert!(state.own_rules.is_none());
    }

    #[test]
    fn an_invalid_rule_is_shown_and_not_sent() {
        let mut state = State::new(Some(""), None);
        type_in(&mut state, "file[z-a]");

        let sent = state.update(Message::Save);

        assert!(sent.is_none());
        let error = state.error.as_deref().expect("an error");
        assert!(error.contains("line 1"), "{error}");
        assert_eq!(state.own_rules.as_deref(), Some(""));
    }

    #[test]
    fn rules_the_sync_could_not_read_are_pointed_out_until_replaced() {
        let mut state = State::new(Some("file[z-a]"), Some("line 1: invalid range"));
        let warning = format!("{UNREADABLE} (line 1: invalid range)");
        assert!(
            iced_test::simulator(state.view())
                .find(warning.as_str())
                .is_ok()
        );

        state.update(Message::RestoreDefaults);

        assert!(state.unreadable.is_none());
        assert!(
            iced_test::simulator(state.view())
                .find(warning.as_str())
                .is_err()
        );
    }

    #[test]
    fn restoring_the_built_in_rules_follows_them_again() {
        let mut state = State::new(Some("*.bak"), None);

        let sent = sent_rules(state.update(Message::RestoreDefaults));

        assert_eq!(sent, Some(None));
        assert_eq!(
            state.content.text().trim_end(),
            DEFAULT_IGNORE_RULES.trim_end()
        );
        assert!(state.own_rules.is_none());
    }
}
