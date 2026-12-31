//! A made-up status for tests.

use lustrum_model::{
    ConfigurationStatus, FirstOf, Following, PricesStatus, Remaining, ServiceFolders, ServiceStatus, SourceMode,
    SourceState, SourceStatus, UpdateStatus,
};

/// 2026-12-28T09:30:00Z.
pub const AT: i64 = 1_798_450_200_000;

pub fn healthy() -> ServiceStatus {
    ServiceStatus {
        program_version: "0.1.0".to_owned(),
        protocol_version: 1,
        database_version: 3,
        folders: ServiceFolders {
            state: "/home/sam/.local/state/lustrum".to_owned(),
            config: "/home/sam/.config/lustrum".to_owned(),
            data: "/home/sam/.local/share/lustrum".to_owned(),
            default_source: "/home/sam/.claude".to_owned(),
        },
        configuration: ConfigurationStatus {
            problem: None,
            waiting: None,
            warnings: FirstOf::new(Vec::new().into_iter()),
        },
        sources: vec![SourceStatus {
            name: "default".to_owned(),
            path: "/home/sam/.claude".to_owned(),
            mode: SourceMode::Auto,
            state: Some(SourceState::Online),
            following: Some(Following::Watching),
            has_sessions_folder: Some(true),
            up_to_date_since: Some(AT),
            reindexing_since: None,
            remaining: Some(Remaining::default()),
            unreadable: FirstOf::new(Vec::new().into_iter()),
            unrecognised_files: FirstOf::new(Vec::new().into_iter()),
            malformed_lines: Vec::new(),
            unknown_types: FirstOf::new(Vec::new().into_iter()),
        }],
        defects: Some(FirstOf::new(Vec::new().into_iter())),
        prices: PricesStatus {
            auto_update: false,
            is_paused: false,
            checking_since: None,
            checked_at: None,
            changed_at: None,
            problem: None,
            skipped_models: FirstOf::new(Vec::new().into_iter()),
        },
        update: Some(UpdateStatus {
            version: None,
            checked_at: Some(AT),
            problem: None,
        }),
        storing_failure: None,
    }
}
