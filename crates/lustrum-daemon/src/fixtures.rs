use std::path::PathBuf;

use lustrum_collect::Online;
use lustrum_model::{Following, Source, SourceMode, SourceState};

use crate::{DataFolder, Folders};

pub fn online(is_complete: bool) -> Online {
    Online {
        following: Following::Watching,
        failures: Vec::new(),
        unread_files: Vec::new(),
        has_sessions_folder: true,
        is_complete,
    }
}

pub fn folders(data: impl Into<PathBuf>) -> Folders {
    Folders {
        config: "/config".into(),
        data: DataFolder::new(data),
        default_source: "/claude".into(),
    }
}

pub fn source(name: &str) -> Source {
    Source {
        name: name.to_owned(),
        path: format!("/home/sam/{name}"),
        agent_type: "claude-code".to_owned(),
        mode: SourceMode::Auto,
        state: SourceState::Online,
    }
}

pub fn home() -> Source {
    Source {
        path: "/home/sam/.claude".to_owned(),
        ..source("home")
    }
}
