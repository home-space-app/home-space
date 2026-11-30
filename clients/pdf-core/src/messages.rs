use serde::{Deserialize, Serialize};

use crate::PageSize;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Open,
    Render {
        request_id: u32,
        page: u32,
        scale: f32,
    },
    Cancel {
        page: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Ready,
    Opened {
        pages: Vec<PageSize>,
    },
    Failed {
        message: String,
    },
    Rendered {
        request_id: u32,
        page: u32,
        width: u32,
        height: u32,
    },
    RenderFailed {
        request_id: u32,
        message: String,
    },
}

impl Request {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a request serializes")
    }

    pub fn from_json(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|err| err.to_string())
    }
}

impl Response {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("a response serializes")
    }

    pub fn from_json(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|err| err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_round_trip() {
        let render = Request::Render {
            request_id: 7,
            page: 2,
            scale: 1.5,
        };
        assert_eq!(Request::from_json(&render.to_json()), Ok(render));
        let cancel = Request::Cancel { page: 2 };
        assert_eq!(Request::from_json(&cancel.to_json()), Ok(cancel));
    }

    #[test]
    fn responses_round_trip() {
        let opened = Response::Opened {
            pages: vec![PageSize {
                width: 612.0,
                height: 792.0,
            }],
        };
        assert_eq!(Response::from_json(&opened.to_json()), Ok(opened));
    }
}
