use std::{collections::HashSet, path::Path};

use client_core::{
    format::human_size,
    listing::{Sort, SortKey},
};
use iced::{
    Alignment, Element, Length,
    alignment::Horizontal,
    widget::{button, column, container, responsive, row, scrollable, space, stack, text},
};
use protocol::{Node, NodeId, NodeKind};

use super::{
    Message,
    anchor::Anchor,
    context_menu::Placement,
    parts::{
        CHECK_LIST_PADDING, COLUMN_GAP, DATE_WIDTH, DIVIDER, HEADER_SIZE, MENU_WIDTH, ROW_HEIGHT,
        ROW_SIZE, SECOND_LINE_SIZE, SIZE_WIDTH, divider, empty, header_bar,
        menu_button as row_menu, muted_cell,
    },
    selection::{Coverage, Selection},
    syncing::{badge_icon, display_path},
};
use crate::{
    ellipsis::{ellipsized, text_width},
    icons::{ICON_SIZE, Icon, Tint, node_icon},
    locale::short_date,
    protected::Protected,
    sync::{Badge, Item, Status},
    theme,
};

pub(super) const ROWS: &str = "rows";
pub(super) const CHECK_WIDTH: f32 = 36.0;
const SORT_ARROW: f32 = 14.0;
const SORT_ARROW_GAP: f32 = 4.0;
const NAME_GAP: f32 = 8.0;
const WAITING_GAP: f32 = 6.0;
const CHECKBOX: f32 = 16.0;
const CHECK_MARK: f32 = 14.0;
const DASH: (f32, f32) = (8.0, 2.0);
const CHECK_HEIGHT: f32 = 32.0;
const ICON_CELL: f32 = 24.0;
const BADGE_RIGHT: f32 = 4.0;
const BADGE_BOTTOM: f32 = 3.0;
const BADGE_DISC: f32 = 14.0;
const BADGE_SIZE: f32 = 13.0;
const NOT_SYNCED: &str = "Not synced";
const NAME_ROOM: f32 = 120.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Columns {
    pub icons: bool,
    pub size: bool,
}

impl Columns {
    pub fn fitting(width: f32) -> Self {
        let fixed = CHECK_LIST_PADDING.left
            + CHECK_LIST_PADDING.right
            + CHECK_WIDTH
            + DATE_WIDTH
            + MENU_WIDTH
            + COLUMN_GAP * 3.0;
        let name = width - fixed;
        let icon = ICON_CELL + BADGE_RIGHT + NAME_GAP;
        let size = SIZE_WIDTH + COLUMN_GAP;
        if name - icon - size >= NAME_ROOM {
            Self {
                icons: true,
                size: true,
            }
        } else {
            Self {
                icons: false,
                size: name - size >= NAME_ROOM,
            }
        }
    }
}

pub fn header<'a>(coverage: Coverage, sort: Sort, columns: Columns) -> Element<'a, Message> {
    let cells = row![
        check(coverage, Message::ToggleAll),
        sort_button("Name", SortKey::Name, sort, Length::Fill, Alignment::Start),
    ]
    .push(columns.size.then(|| {
        sort_button(
            "Size",
            SortKey::Size,
            sort,
            SIZE_WIDTH.into(),
            Alignment::End,
        )
    }))
    .extend([
        sort_button(
            "Modified",
            SortKey::Modified,
            sort,
            DATE_WIDTH.into(),
            Alignment::End,
        ),
        space().width(MENU_WIDTH).into(),
    ]);
    header_bar(cells, CHECK_LIST_PADDING)
}

fn sort_button(
    title: &str,
    key: SortKey,
    sort: Sort,
    width: Length,
    align: Alignment,
) -> Element<'_, Message> {
    let arrow = match (sort.key == key, sort.descending) {
        (false, _) => None,
        (true, false) => Some(Icon::Up),
        (true, true) => Some(Icon::Down),
    };
    let label = row![
        text(title.to_uppercase())
            .size(HEADER_SIZE)
            .font(theme::SEMIBOLD),
        arrow.map(|arrow| arrow.view(SORT_ARROW, Tint::Muted))
    ]
    .spacing(SORT_ARROW_GAP)
    .align_y(Alignment::Center);
    button(container(label).width(Length::Fill).align_x(align))
        .padding(0)
        .width(width)
        .style(theme::column_title)
        .on_press(Message::SortBy(key))
        .into()
}

pub fn rows<'a>(
    nodes: &'a [Node],
    folder: Option<NodeId>,
    selection: &Selection,
    sync: &'a Status,
    protected: &Protected,
    columns: Columns,
) -> Element<'a, Message> {
    let listed: HashSet<&str> = nodes.iter().map(|node| node.name.as_str()).collect();
    let mut waiting: Vec<&Item> = sync
        .new_uploads_in(folder)
        .filter(|item| !listed.contains(item.name.as_str()))
        .collect();
    waiting.sort_by_cached_key(|item| item.name.to_lowercase());
    if nodes.is_empty() && waiting.is_empty() {
        empty("Nothing here yet. Drop files anywhere to upload.")
    } else {
        let rows = nodes
            .iter()
            .map(|node| {
                let badge = sync.badge(Some(node.id));
                let line = second_line(
                    node,
                    badge,
                    sync.location(Some(node.id)),
                    sync.location(folder),
                );
                node_row(
                    node,
                    selection.contains(node.id),
                    badge,
                    line,
                    columns,
                    protected.lock_of(node.id),
                )
            })
            .chain(waiting.into_iter().map(|item| pending_row(item, columns)));
        scrollable(column(rows.flat_map(|row| [row, divider()])))
            .id(ROWS)
            .height(Length::Fill)
            .on_scroll(Message::GridScrolled)
            .into()
    }
}

pub(super) fn reveal_offset(index: usize, offset: f32, height: f32) -> Option<f32> {
    let top = index as f32 * (ROW_HEIGHT + DIVIDER);
    let bottom = top + ROW_HEIGHT;
    if top < offset {
        Some(top)
    } else if bottom > offset + height {
        Some(bottom - height)
    } else {
        None
    }
}

fn second_line(
    node: &Node,
    badge: Option<Badge>,
    location: Option<&Path>,
    folder_location: Option<&Path>,
) -> Option<String> {
    if badge == Some(Badge::Disabled) {
        return Some(NOT_SYNCED.to_owned());
    }
    let location = location?;
    let inside = folder_location.is_some_and(|folder| folder.join(&node.name) == location);
    (!inside).then(|| format!("Syncs to {}", display_path(location)))
}

fn node_row(
    node: &Node,
    selected: bool,
    badge: Option<Badge>,
    second_line: Option<String>,
    columns: Columns,
    lock: Option<bool>,
) -> Element<'_, Message> {
    let icon = match (node_icon(node), badge, lock) {
        (_, _, Some(true)) => Icon::LockOpen,
        (_, _, Some(false)) => Icon::Lock,
        (Icon::Folder, Some(Badge::Disabled), None) => Icon::FolderOutline,
        (icon, _, None) => icon,
    };
    let tint = match icon {
        Icon::Folder | Icon::Lock | Icon::LockOpen => Tint::Accent,
        Icon::FolderOutline => Tint::AccentFaded,
        _ => Tint::Text,
    };
    let size = match node.kind {
        NodeKind::Folder => String::new(),
        NodeKind::File => human_size(node.size),
    };
    let coverage = if selected {
        Coverage::All
    } else {
        Coverage::None
    };
    let name: Element<'_, Message> = match node.kind {
        NodeKind::Folder => folder_link(
            node,
            columns.icons.then_some((icon, tint, badge)),
            second_line,
        ),
        NodeKind::File => row![]
            .push(
                columns
                    .icons
                    .then(|| badged(icon.view(ICON_SIZE, tint), badge)),
            )
            .push(name_cell(node.name.as_str(), second_line))
            .spacing(NAME_GAP)
            .align_y(Alignment::Center)
            .width(Length::Fill)
            .into(),
    };
    let cells = row![check(coverage, Message::Toggle(node.id)), name,]
        .push(
            columns
                .size
                .then(|| muted_cell(size, SIZE_WIDTH, Alignment::End)),
        )
        .extend([
            muted_cell(short_date(node.updated_at), DATE_WIDTH, Alignment::End),
            menu_button(node.id),
        ])
        .spacing(COLUMN_GAP)
        .height(Length::Fill)
        .align_y(Alignment::Center);
    let row_button = button(cells)
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .padding(CHECK_LIST_PADDING)
        .style(theme::row(selected))
        .on_press(Message::Click(node.id));
    let id = node.id;
    Anchor::new(row_button)
        .on_right_press(move |cursor| Message::ContextMenu(id, Placement::cursor(cursor)))
        .into()
}

fn folder_link(
    node: &Node,
    icon: Option<(Icon, Tint, Option<Badge>)>,
    second_line: Option<String>,
) -> Element<'_, Message> {
    let id = node.id;
    let name = node.name.as_str();
    responsive(move |bounds| {
        let icon_room = icon.map_or(0.0, |_| ICON_CELL + BADGE_RIGHT + NAME_GAP);
        let room = bounds.width - icon_room;
        let second_width = second_line
            .as_deref()
            .map_or(0.0, |second| text_width(second, SECOND_LINE_SIZE));
        let width = text_width(name, ROW_SIZE)
            .max(second_width)
            .ceil()
            .min(room)
            .max(0.0);
        let content = row![]
            .push(icon.map(|(icon, tint, badge)| badged(icon.view(ICON_SIZE, tint), badge)))
            .push(container(name_cell(name, second_line.clone())).width(width))
            .spacing(NAME_GAP)
            .align_y(Alignment::Center);
        button(content)
            .padding(0)
            .style(theme::name_link)
            .on_press(Message::OpenFolderLink(id))
            .into()
    })
    .height(Length::Shrink)
    .into()
}

fn pending_row(item: &Item, columns: Columns) -> Element<'_, Message> {
    let icon = if item.is_folder() {
        Icon::Folder
    } else {
        Icon::Other
    };
    let size = if item.is_folder() {
        String::new()
    } else {
        human_size(i64::try_from(item.size).unwrap_or(i64::MAX))
    };
    let waiting = row![
        Icon::Update.view(ICON_SIZE, Tint::Muted),
        text("pending sync").size(ROW_SIZE)
    ]
    .spacing(WAITING_GAP)
    .align_y(Alignment::Center);
    let cells = row![
        space().width(CHECK_WIDTH),
        row![]
            .push(
                columns
                    .icons
                    .then(|| badged(icon.view(ICON_SIZE, Tint::Disabled), None))
            )
            .push(ellipsized(item.name.as_str(), ROW_SIZE, Alignment::Start).width(Length::Fill))
            .spacing(NAME_GAP)
            .align_y(Alignment::Center)
            .width(Length::Fill),
    ]
    .push(
        columns
            .size
            .then(|| ellipsized(size, ROW_SIZE, Alignment::End).width(SIZE_WIDTH)),
    )
    .push(container(waiting).align_right(DATE_WIDTH + COLUMN_GAP + MENU_WIDTH))
    .spacing(COLUMN_GAP)
    .height(Length::Fill)
    .align_y(Alignment::Center);
    container(cells)
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .padding(CHECK_LIST_PADDING)
        .style(theme::disabled)
        .into()
}

fn menu_button<'a>(id: NodeId) -> Element<'a, Message> {
    row_menu(Message::CloseMenu, move |bounds| {
        Message::ContextMenu(id, Placement::hanging(bounds, Horizontal::Right))
    })
}

fn name_cell(name: &str, second: Option<String>) -> Element<'_, Message> {
    let name = ellipsized(name, ROW_SIZE, Alignment::Start).width(Length::Fill);
    match second {
        Some(second) => column![
            name,
            container(ellipsized(second, SECOND_LINE_SIZE, Alignment::Start).width(Length::Fill))
                .style(theme::muted)
        ]
        .width(Length::Fill)
        .into(),
        None => name.into(),
    }
}

fn badged(icon: Element<'_, Message>, badge: Option<Badge>) -> Element<'_, Message> {
    let width = ICON_CELL + BADGE_RIGHT;
    let height = ICON_CELL + BADGE_BOTTOM;
    let mut layers = vec![
        container(icon)
            .center_x(ICON_CELL)
            .center_y(ICON_CELL)
            .into(),
    ];
    if let Some(badge) = badge {
        let (badge, tint) = badge_icon(badge);
        let disc = container(badge.view(BADGE_SIZE, tint))
            .center(BADGE_DISC)
            .style(theme::badge);
        layers.push(
            container(disc)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_right(Length::Fill)
                .align_bottom(Length::Fill)
                .into(),
        );
    }
    stack(layers).width(width).height(height).into()
}

pub(super) fn check<'a, M: Clone + 'a>(coverage: Coverage, message: M) -> Element<'a, M> {
    let mark: Element<'a, M> = match coverage {
        Coverage::None => space().into(),
        Coverage::Some => container(space())
            .width(DASH.0)
            .height(DASH.1)
            .style(theme::checkbox_dash)
            .into(),
        Coverage::All => Icon::Check.view(CHECK_MARK, Tint::OnAccent),
    };
    let checkbox = container(mark)
        .center(CHECKBOX)
        .style(theme::checkbox(coverage != Coverage::None));
    button(container(checkbox).center_y(CHECK_HEIGHT))
        .padding(0)
        .width(CHECK_WIDTH)
        .style(button::text)
        .on_press(message)
        .into()
}

#[cfg(test)]
mod tests {
    use protocol::NodeId;
    use time::OffsetDateTime;
    use uuid::Uuid;

    use super::*;

    fn folder(name: &str) -> Node {
        Node {
            id: NodeId(Uuid::nil()),
            parent_id: None,
            kind: NodeKind::Folder,
            name: name.to_owned(),
            size: 0,
            sha256: None,
            mime: String::new(),
            version: 1,
            created_at: OffsetDateTime::UNIX_EPOCH,
            updated_at: OffsetDateTime::UNIX_EPOCH,
            edited_on: None,
        }
    }

    #[test]
    fn a_row_in_view_needs_no_scrolling() {
        let step = ROW_HEIGHT + DIVIDER;
        assert_eq!(reveal_offset(2, step, step * 3.0), None);
    }

    #[test]
    fn a_row_above_the_view_scrolls_to_its_top() {
        let step = ROW_HEIGHT + DIVIDER;
        assert_eq!(reveal_offset(1, step * 3.0, step * 3.0), Some(step));
    }

    #[test]
    fn a_row_below_the_view_scrolls_to_its_bottom() {
        let step = ROW_HEIGHT + DIVIDER;
        let height = step * 3.0;
        assert_eq!(
            reveal_offset(4, 0.0, height),
            Some(step * 4.0 + ROW_HEIGHT - height)
        );
    }

    #[test]
    fn a_folder_syncing_inside_the_folders_location_says_nothing_more() {
        let line = second_line(
            &folder("Books"),
            Some(Badge::Synced),
            Some(Path::new("/sync/Books")),
            Some(Path::new("/sync")),
        );
        assert_eq!(line, None);
    }

    #[test]
    fn a_folder_syncing_elsewhere_says_where() {
        let line = second_line(
            &folder("Images"),
            Some(Badge::Synced),
            Some(Path::new("/photos")),
            Some(Path::new("/sync")),
        );
        assert_eq!(line.as_deref(), Some("Syncs to /photos"));
    }

    #[test]
    fn a_synced_folder_in_an_unsynced_folder_says_where() {
        let line = second_line(
            &folder("Images"),
            Some(Badge::Synced),
            Some(Path::new("/photos")),
            None,
        );
        assert_eq!(line.as_deref(), Some("Syncs to /photos"));
    }

    #[test]
    fn a_folder_left_out_says_so() {
        let line = second_line(
            &folder("Skip"),
            Some(Badge::Disabled),
            None,
            Some(Path::new("/sync")),
        );
        assert_eq!(line.as_deref(), Some(NOT_SYNCED));
    }

    #[test]
    fn a_wide_grid_shows_every_column() {
        let columns = Columns::fitting(800.0);
        assert!(columns.icons && columns.size);
    }

    #[test]
    fn a_narrower_grid_drops_the_icons_before_the_size() {
        assert_eq!(
            Columns::fitting(550.0),
            Columns {
                icons: false,
                size: true
            }
        );
    }

    #[test]
    fn a_narrow_grid_drops_the_size_too() {
        assert_eq!(
            Columns::fitting(400.0),
            Columns {
                icons: false,
                size: false
            }
        );
    }

    #[test]
    fn a_file_says_nothing_more() {
        assert_eq!(second_line(&folder("a"), None, None, None), None);
    }
}
