use iced::{
    Alignment, Element, Length,
    widget::{button, column, container, row, scrollable, space, text, text_input},
};

use client_core::people::{PersonKind, Pickable, matching};

use super::parts::{self, SECOND_LINE_SIZE, divider};
use crate::{
    icons::{Icon, Tint},
    theme,
};

pub const MIN_WIDTH: f32 = 300.0;
const LIST_HEIGHT: f32 = 180.0;
const PADDING: f32 = 6.0;
const GAP: f32 = 4.0;
const ROW_GAP: f32 = 12.0;
const ROW_HEIGHT: f32 = 36.0;
const ROW_PADDING: [f32; 2] = [0.0, 10.0];
const NOTE_PADDING: [f32; 2] = [8.0, 10.0];
const CHECKBOX: f32 = 18.0;
const CHECK_MARK: f32 = 14.0;
const AVATAR: f32 = 22.0;
const AVATAR_ICON: f32 = 14.0;
const SEARCH_PEOPLE: &str = "Search people";
const NOBODY_MATCHES: &str = "Nobody else matches.";
const SERVER_ONLY: &str = "Only people on this server are listed.";

pub struct Picker<'a, P, M> {
    pub people: &'a [P],
    pub query: &'a str,
    pub search_id: &'static str,
    pub width: f32,
    pub on_query: fn(String) -> M,
    pub on_toggle: fn(P) -> M,
}

impl<'a, P: Pickable, M: Clone + 'a> Picker<'a, P, M> {
    pub fn view(self, picked: impl Fn(P::Id) -> bool) -> Element<'a, M> {
        let shown = matching(self.people, self.query);
        let rows: Element<'a, M> = if shown.is_empty() {
            container(text(NOBODY_MATCHES).style(theme::muted_text))
                .padding(NOTE_PADDING)
                .into()
        } else {
            let rows = shown.into_iter().map(|person| {
                person_row(
                    person,
                    picked(person.id()),
                    (self.on_toggle)(person.clone()),
                )
            });
            scrollable(column(rows)).into()
        };
        container(
            column![
                text_input(SEARCH_PEOPLE, self.query)
                    .id(self.search_id)
                    .style(theme::input)
                    .padding(parts::FIELD_PADDING)
                    .on_input(self.on_query),
                container(rows).max_height(LIST_HEIGHT),
                divider(),
                container(
                    text(SERVER_ONLY)
                        .size(SECOND_LINE_SIZE)
                        .style(theme::muted_text)
                )
                .padding(NOTE_PADDING),
            ]
            .spacing(GAP),
        )
        .padding(PADDING)
        .width(self.width.max(MIN_WIDTH))
        .style(theme::menu)
        .into()
    }
}

fn person_row<'a, P: Pickable, M: Clone + 'a>(
    person: &'a P,
    picked: bool,
    on_press: M,
) -> Element<'a, M> {
    button(
        row![
            checkbox(picked),
            avatar(person.kind(), AVATAR, AVATAR_ICON),
            text(person.name())
        ]
        .spacing(ROW_GAP)
        .height(Length::Fill)
        .align_y(Alignment::Center),
    )
    .padding(ROW_PADDING)
    .width(Length::Fill)
    .height(ROW_HEIGHT)
    .style(theme::tool)
    .on_press(on_press)
    .into()
}

pub fn avatar<'a, M: 'a>(kind: PersonKind, size: f32, icon_size: f32) -> Element<'a, M> {
    let icon = match kind {
        PersonKind::Group => Icon::Group,
        PersonKind::User => Icon::Person,
    };
    container(icon.view(icon_size, Tint::Accent))
        .center(size)
        .style(theme::avatar)
        .into()
}

fn checkbox<'a, M: 'a>(checked: bool) -> Element<'a, M> {
    let mark: Element<'a, M> = if checked {
        Icon::Check.view(CHECK_MARK, Tint::OnAccent)
    } else {
        space().into()
    };
    container(mark)
        .center(CHECKBOX)
        .style(theme::checkbox(checked))
        .into()
}

#[cfg(test)]
mod tests {
    use iced_test::simulator;
    use protocol::{UserId, UserRef};
    use uuid::Uuid;

    use super::*;

    const ROUNDING: f32 = 1.0;

    #[test]
    fn a_person_sits_in_the_middle_of_their_row() {
        let ana = UserRef {
            id: UserId(Uuid::from_u128(1)),
            username: "ana".to_owned(),
        };
        let mut ui = simulator(person_row(&ana, false, ()));
        let middle = ui.find("ana").unwrap().bounds().center_y();
        assert!((middle - ROW_HEIGHT / 2.0).abs() <= ROUNDING, "{middle}");
    }
}
