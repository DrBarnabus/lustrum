use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};

use lustrum_model::ServiceStatus;
use lustrum_protocol::Freshness;
use lustrum_store::LastChange;

use super::connection::Connection;
use crate::status::StatusBoard;

/// Tells subscribed clients that stored data or anything in the status has changed, apart from progress.
#[derive(Default)]
pub struct ChangeFeed(Mutex<Feed>);

#[derive(Default)]
struct Feed {
    last_change: Option<LastChange>,
    is_importing: bool,
    /// As it was last told of, without progress.
    status: Option<ServiceStatus>,
    subscribers: Vec<Weak<Connection>>,
}

impl ChangeFeed {
    /// Never waits for a client. The same change can be told of any number of times.
    pub fn tell(&self, last_change: Option<LastChange>, status: &StatusBoard) {
        let mut feed = self.lock();
        let is_importing = status.is_importing();
        let has_changed = (feed.last_change, feed.is_importing) != (last_change, is_importing);
        (feed.last_change, feed.is_importing) = (last_change, is_importing);
        if feed.has_news(status) || has_changed {
            feed.notify();
        }
    }

    /// As [`Self::tell`], for something that could not be stored.
    pub fn tell_of_failure(&self, status: &StatusBoard) {
        let last_change = self.lock().last_change;
        self.tell(last_change, status);
    }

    /// Tells of news in the status, even though the data is as fresh as before. Never waits for a client.
    pub fn tell_of_status(&self, status: &StatusBoard) {
        let mut feed = self.lock();
        if feed.has_news(status) {
            feed.notify();
        }
    }

    pub fn freshness(&self) -> Freshness {
        self.lock().freshness()
    }

    /// Everything that is told of later than this reaches the connection.
    pub fn subscribe(&self, connection: &Arc<Connection>, id: u64, slot: Option<String>) {
        let mut feed = self.lock();
        connection.begin_subscription(id, slot, feed.freshness());
        let subscriber = Arc::downgrade(connection);
        if !feed.subscribers.iter().any(|other| other.ptr_eq(&subscriber)) {
            feed.subscribers.push(subscriber);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Feed> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Feed {
    fn has_news(&mut self, status: &StatusBoard) -> bool {
        let status = Some(status.describe_without_progress());
        let has_news = self.status != status;
        self.status = status;
        has_news
    }

    fn notify(&mut self) {
        let freshness = self.freshness();
        self.subscribers.retain(|subscriber| match subscriber.upgrade() {
            Some(connection) => {
                connection.note_change(freshness);
                true
            }
            None => false,
        });
    }

    fn freshness(&self) -> Freshness {
        Freshness {
            changed_at: self.last_change.map(|change| change.stored_at),
            is_importing: self.is_importing,
        }
    }
}

impl fmt::Debug for ChangeFeed {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ChangeFeed").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::{io::ErrorKind, path::Path};

    use lustrum_collect::{Online, claude_code::Failure};
    use lustrum_model::{
        Defect, Following, Measure, PollReason, PriceCheckFailure, PriceCheckProblem, SessionKey, SkipReason,
        SkippedCount, Source, SourceMode, SourceState, StoringFailureReason, UpdateCheckProblem, UpdateProblem,
    };

    use super::*;
    use crate::{Config, ConfigError, DataFolder, Folders, status::Understood};

    fn online() -> Online {
        Online {
            following: Following::Watching,
            failures: Vec::new(),
            unread_files: Vec::new(),
            has_sessions_folder: true,
            is_complete: true,
        }
    }

    #[test]
    fn whatever_the_status_says_differently_is_news_once() {
        let folders = Folders {
            config: "/config".into(),
            data: DataFolder::new("/data"),
            default_source: "/claude".into(),
        };
        let status = StatusBoard::new(Path::new("/state"), &folders, 1);
        status.list(&[Source {
            name: "home".to_owned(),
            path: "/home/sam/.claude".to_owned(),
            agent_type: "claude-code".to_owned(),
            mode: SourceMode::Auto,
            state: SourceState::Online,
        }]);
        let told = |online| drop(status.note_online("home", online, 1));
        let unreadable = || Failure {
            path: "projects/orchard".to_owned(),
            error: ErrorKind::PermissionDenied,
        };
        let malformed = || SkippedCount {
            reason: SkipReason::Malformed {
                error: "invalid_json".to_owned(),
            },
            times: 1,
        };
        let defect = |computed| Defect {
            session: SessionKey {
                agent_type: "claude-code".to_owned(),
                id: "pear".to_owned(),
            },
            model: Some("model-a".to_owned()),
            measure: Measure::Output,
            computed,
            recorded: 100,
        };
        let feed = ChangeFeed::default();
        let has_news = || feed.lock().has_news(&status);
        assert!(has_news());

        let happenings: [(&str, &dyn Fn()); 27] = [
            ("online", &|| told(online())),
            ("unreadable", &|| {
                told(Online {
                    failures: vec![unreadable()],
                    ..online()
                });
            }),
            ("readable again", &|| told(online())),
            ("unrecognised", &|| {
                told(Online {
                    unread_files: vec!["pears.bin".to_owned()],
                    ..online()
                });
            }),
            ("polling", &|| {
                told(Online {
                    following: Following::Polling(PollReason::MissedChange),
                    ..online()
                });
            }),
            ("malformed", &|| {
                status.note_skipped("home", [("item".to_owned(), vec![malformed()])].into());
            }),
            ("a reindex", &|| assert_eq!(status.note_reindex(None, 2), Some(true))),
            ("its end", &|| status.note_reindexed("home", 1)),
            ("the first search", &|| status.note_defects([].into_iter())),
            ("a defect", &|| status.note_defects([defect(200)].into_iter())),
            ("a larger defect", &|| status.note_defects([defect(300)].into_iter())),
            ("a storing failure", &|| {
                status.note_storing_failure("home", StoringFailureReason::DiskFull, 3);
            }),
            ("offline", &|| status.note_offline("home")),
            ("a problem with the configuration", &|| {
                status.note_configuration_problem(&ConfigError::NoName(1), 4);
            }),
            ("a file without a source", &|| {
                let understood = Understood::NamesNoSource { takes_effect_at: 60 };
                assert!(status.note_configuration_understood(understood, 5));
            }),
            ("a change", &|| {
                assert!(!status.note_configuration_understood(Understood::Changed, 6));
            }),
            ("its end", &|| status.note_configuration_stored(1)),
            ("another source", &|| status.list(&[])),
            ("a setting", &|| {
                status.configure(&Config {
                    sources: Vec::new(),
                    uses_default_source: false,
                    price_overrides: Vec::new(),
                    auto_update_prices: true,
                    check_updates: true,
                    warnings: Vec::new(),
                });
            }),
            ("a look for newer prices", &|| assert!(status.note_price_check_begun(7))),
            ("its failure", &|| {
                let problem = PriceCheckProblem::TimedOut;
                status.note_price_check_failed(PriceCheckFailure { at: 8, problem });
            }),
            ("another look", &|| assert!(status.note_price_check_begun(9))),
            ("its end", &|| status.note_prices_checked(Vec::new(), false, 10)),
            ("the first look for a newer release", &|| status.note_updates_begun(11)),
            ("its end", &|| status.note_update_checked(None, 12)),
            ("a newer release", &|| {
                status.note_update_checked(Some("0.2.1".to_owned()), 13);
            }),
            ("a failure to look", &|| {
                status.note_update_check_failed(UpdateProblem {
                    at: 14,
                    kind: UpdateCheckProblem::TimedOut,
                    message: "it took too long".to_owned(),
                });
            }),
        ];
        for (what, happen) in happenings {
            assert!(!has_news(), "before {what}");
            happen();
            assert!(has_news(), "{what}");
        }
        assert!(!has_news());
    }
}
