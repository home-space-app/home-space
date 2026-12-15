use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use leptos_router::params::ParamsMap;
use protocol::{NodeId, encoding::percent_encode};
use uuid::Uuid;

pub use protocol::paths::short_id;

const HOME_PATH: &str = "/";
const FOLDER_PREFIX: &str = "/folder/";

pub fn folder(id: NodeId) -> String {
    protocol::paths::web_folder(Some(id))
}

pub fn is_folder_path(path: &str) -> bool {
    path == HOME_PATH || path.starts_with(FOLDER_PREFIX)
}

pub const FILE_PARAM: &str = "file";

pub fn with_viewer(path: &str, search: &str, id: Option<NodeId>) -> String {
    with_param(path, search, FILE_PARAM, id.map(short_id).as_deref())
}

pub fn is_on_page(href: &str, path: &str) -> bool {
    href.split(['?', '#']).next() == Some(path)
}

pub fn with_param(path: &str, search: &str, key: &str, value: Option<&str>) -> String {
    let mut pairs: Vec<String> = search
        .trim_start_matches('?')
        .split('&')
        .filter(|pair| !pair.is_empty() && pair.split('=').next() != Some(key))
        .map(str::to_owned)
        .collect();
    if let Some(value) = value {
        pairs.push(format!("{key}={value}"));
    }
    if pairs.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{}", pairs.join("&"))
    }
}

pub const TRASH_PATH: &str = "/trash";

pub const SETTINGS_PATH: &str = "/settings";
pub const DEVICES_PATH: &str = "/settings/devices";
pub const SHARES_PATH: &str = "/settings/shares";
pub const DUPLICATES_PATH: &str = "/settings/duplicates";

pub const SHARED_PATH: &str = "/shared";

pub const TRANSFERS_PATH: &str = "/transfers";
pub const TRANSFERS_SENT_PATH: &str = "/transfers/sent";

pub const ADMIN_PATH: &str = "/admin";
pub const ADMIN_USERS_PATH: &str = "/admin/users";
pub const ADMIN_GROUPS_PATH: &str = "/admin/groups";

pub const SEARCH_PATH: &str = "/search";
pub const SEARCH_PARAM: &str = "q";

pub fn search(query: &str) -> String {
    let encoded = percent_encode(query);
    format!("{SEARCH_PATH}?{SEARCH_PARAM}={encoded}")
}

pub const SHARE_PATH_PARAM: &str = "path";
const SHARE_PATH_SEPARATOR: char = '.';

pub fn shared_folder(token: &str, trail: &[NodeId]) -> String {
    let page = protocol::paths::web_share(token);
    if trail.is_empty() {
        page
    } else {
        format!("{page}?{SHARE_PATH_PARAM}={}", share_path(trail))
    }
}

pub const SHARED_VIEW_PARAM: &str = "view";

pub fn received_folder(share: Uuid, trail: &[NodeId]) -> String {
    let page = format!("{SHARED_PATH}/{share}");
    if trail.is_empty() {
        page
    } else {
        format!("{page}?{SHARE_PATH_PARAM}={}", share_path(trail))
    }
}

pub fn received_file(share: Uuid, trail: &[NodeId], file: NodeId) -> String {
    let view = format!("{SHARED_VIEW_PARAM}={}", short_id(file));
    if trail.is_empty() {
        format!("{SHARED_PATH}/{share}?{view}")
    } else {
        format!("{}&{view}", received_folder(share, trail))
    }
}

fn share_path(trail: &[NodeId]) -> String {
    trail
        .iter()
        .map(|id| short_id(*id))
        .collect::<Vec<_>>()
        .join(&SHARE_PATH_SEPARATOR.to_string())
}

pub fn share_trail(query: &ParamsMap) -> Vec<NodeId> {
    query
        .get(SHARE_PATH_PARAM)
        .map(|path| parse_share_path(&path))
        .unwrap_or_default()
}

pub fn parse_share_path(value: &str) -> Vec<NodeId> {
    value
        .split(SHARE_PATH_SEPARATOR)
        .map_while(parse_id)
        .collect()
}

pub fn parse_id(value: &str) -> Option<NodeId> {
    URL_SAFE_NO_PAD
        .decode(value)
        .ok()
        .and_then(|bytes| Uuid::from_slice(&bytes).ok())
        .map(NodeId::from)
        .or_else(|| value.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id() -> NodeId {
        NodeId::from(Uuid::from_u128(0x0192_f3a4_7b1c_7d2e_9f00_1a2b_3c4d_5e6f))
    }

    #[test]
    fn folder_path_uses_the_short_form() {
        let path = folder(id());
        assert_eq!(path.len(), "/folder/".len() + 22);
        assert_eq!(parse_id(path.strip_prefix("/folder/").unwrap()), Some(id()));
    }

    #[test]
    fn the_viewer_opens_over_the_page_in_the_short_form() {
        let url = with_viewer("/settings/duplicates", "", Some(id()));
        let short = url.strip_prefix("/settings/duplicates?file=");
        assert_eq!(short.and_then(parse_id), Some(id()));
    }

    #[test]
    fn the_viewer_keeps_the_rest_of_the_query() {
        let other = NodeId::from(Uuid::from_u128(7));
        let open = format!("q=a%20b&file={}", short_id(other));
        assert_eq!(
            with_viewer("/search", &open, Some(id())),
            format!("/search?q=a%20b&file={}", short_id(id()))
        );
        assert_eq!(with_viewer("/search", &open, None), "/search?q=a%20b");
    }

    #[test]
    fn closing_the_viewer_drops_the_query_it_had() {
        let open = format!("?file={}", short_id(id()));
        assert_eq!(with_viewer("/", &open, None), "/");
    }

    #[test]
    fn opening_or_closing_the_viewer_stays_on_the_page() {
        let open = with_viewer("/search", "q=a", Some(id()));
        assert!(is_on_page(&open, "/search"));
        assert!(is_on_page("/search", "/search"));
        assert!(!is_on_page(&folder(id()), "/"));
        assert!(!is_on_page("/searching?q=a", "/search"));
    }

    #[test]
    fn only_home_and_folders_are_folder_paths() {
        assert!(is_folder_path("/"));
        assert!(is_folder_path(&folder(id())));
        assert!(!is_folder_path(SEARCH_PATH));
    }

    #[test]
    fn legacy_hex_form_still_parses() {
        assert_eq!(parse_id(&id().to_string()), Some(id()));
    }

    #[test]
    fn search_path_percent_encodes_the_query() {
        assert_eq!(search("a b&c/ü"), "/search?q=a%20b%26c%2F%C3%BC");
    }

    #[test]
    fn a_share_page_at_its_top_has_no_path() {
        assert_eq!(shared_folder("tok", &[]), "/s/tok");
    }

    #[test]
    fn a_share_page_path_round_trips() {
        let other = NodeId::from(Uuid::from_u128(7));
        let url = shared_folder("tok", &[id(), other]);
        let path = url.strip_prefix("/s/tok?path=").unwrap_or_default();
        assert_eq!(parse_share_path(path), vec![id(), other]);
    }

    #[test]
    fn a_share_page_path_stops_at_a_bad_id() {
        let path = format!("{}.nope.{}", short_id(id()), short_id(id()));
        assert_eq!(parse_share_path(&path), vec![id()]);
    }

    #[test]
    fn an_empty_share_page_path_names_no_folder() {
        assert_eq!(parse_share_path(""), Vec::<NodeId>::new());
    }

    #[test]
    fn a_received_file_names_its_folder_and_itself() {
        let share = Uuid::from_u128(3);
        let file = NodeId::from(Uuid::from_u128(7));
        assert_eq!(
            received_file(share, &[], file),
            format!("/shared/{share}?view={}", short_id(file))
        );
        assert_eq!(
            received_file(share, &[id()], file),
            format!(
                "/shared/{share}?path={}&view={}",
                short_id(id()),
                short_id(file)
            )
        );
    }

    #[test]
    fn garbage_is_rejected() {
        assert_eq!(parse_id("nope"), None);
        assert_eq!(parse_id(""), None);
    }
}
