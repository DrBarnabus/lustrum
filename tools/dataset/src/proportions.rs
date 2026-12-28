//! The shape of the dataset: how use is spread across sessions, messages, tokens, tools and time.

use lustrum_model::{RequestPurpose, StartedBy, ToolKind};

use crate::sample::Curve;

pub const MAIN_MESSAGES: Curve = &[
    (0.0, 1.0),
    (0.1, 3.0),
    (0.5, 20.0),
    (0.9, 180.0),
    (0.99, 320.0),
    (1.0, 330.0),
];
pub const SUBAGENT_MESSAGES: Curve = &[
    (0.0, 1.0),
    (0.1, 4.0),
    (0.5, 12.0),
    (0.9, 57.0),
    (0.99, 120.0),
    (1.0, 280.0),
];
pub const SESSIONS_WITHOUT_SUBAGENTS: f64 = 0.55;
pub const SUBAGENTS: Curve = &[
    (0.55, 1.0),
    (0.7, 4.0),
    (0.9, 10.0),
    (0.95, 25.0),
    (0.99, 40.0),
    (1.0, 50.0),
];
/// How often a session's size decides how many subagents, directories and branches it has.
pub const FOLLOWS_SIZE: f64 = 0.75;
pub const TURNS: Curve = &[
    (0.0, 1.0),
    (0.3, 1.0),
    (0.5, 2.0),
    (0.9, 25.0),
    (0.99, 140.0),
    (1.0, 150.0),
];
pub const TURN_MESSAGES: Curve = &[
    (0.0, 1.0),
    (0.2, 1.0),
    (0.5, 2.0),
    (0.9, 10.0),
    (0.99, 50.0),
    (1.0, 100.0),
];
pub const TOOL_CALLS_IN_A_MESSAGE: &[(u8, f64)] = &[(1, 87.0), (2, 9.0), (3, 2.0), (4, 1.0), (5, 1.0)];
pub const MOST_TOOL_CALLS_IN_A_MESSAGE: u8 = 20;

pub struct TokenCurves {
    pub input_of_four: f64,
    pub cache_read: Curve,
    /// How often what an earlier message left in the cache is nearly all gone, and has to be written again.
    pub expired_cache: f64,
    pub cache_write: Curve,
    pub output: Curve,
    pub thinking: Curve,
    pub first_context: Curve,
}

pub const MAIN_TOKENS: TokenCurves = TokenCurves {
    input_of_four: 0.15,
    cache_read: &[
        (0.02, 0.0),
        (0.1, 62_000.0),
        (0.5, 160_000.0),
        (0.9, 340_000.0),
        (0.99, 520_000.0),
        (1.0, 570_000.0),
    ],
    expired_cache: 0.002,
    cache_write: &[
        (0.0, 0.0),
        (0.1, 340.0),
        (0.5, 1_200.0),
        (0.9, 4_500.0),
        (0.99, 40_000.0),
        (0.999, 70_000.0),
        (1.0, 560_000.0),
    ],
    output: &[
        (0.0, 5.0),
        (0.1, 100.0),
        (0.5, 390.0),
        (0.9, 1_700.0),
        (0.99, 8_100.0),
        (0.999, 16_000.0),
        (1.0, 90_000.0),
    ],
    thinking: &[
        (0.3, 0.0),
        (0.5, 63.0),
        (0.9, 600.0),
        (0.99, 4_100.0),
        (0.999, 9_000.0),
        (1.0, 90_000.0),
    ],
    first_context: &[
        (0.0, 18_000.0),
        (0.1, 24_000.0),
        (0.5, 28_000.0),
        (0.9, 47_000.0),
        (1.0, 65_000.0),
    ],
};

pub const SUBAGENT_TOKENS: TokenCurves = TokenCurves {
    input_of_four: 0.05,
    cache_read: &[
        (0.02, 0.0),
        (0.1, 19_000.0),
        (0.5, 110_000.0),
        (0.9, 250_000.0),
        (0.99, 490_000.0),
        (1.0, 570_000.0),
    ],
    expired_cache: 0.02,
    cache_write: &[
        (0.0, 0.0),
        (0.1, 570.0),
        (0.5, 2_200.0),
        (0.9, 8_000.0),
        (0.99, 45_000.0),
        (0.999, 80_000.0),
        (1.0, 560_000.0),
    ],
    output: &[
        (0.0, 10.0),
        (0.1, 150.0),
        (0.5, 380.0),
        (0.9, 2_200.0),
        (0.95, 3_200.0),
        (0.99, 9_600.0),
        (1.0, 34_000.0),
    ],
    thinking: &[
        (0.3, 0.0),
        (0.5, 97.0),
        (0.9, 1_100.0),
        (0.99, 5_700.0),
        (1.0, 31_000.0),
    ],
    first_context: &[
        (0.0, 6_000.0),
        (0.1, 8_700.0),
        (0.5, 13_000.0),
        (0.9, 36_000.0),
        (1.0, 58_000.0),
    ],
};
pub const MOST_CONTEXT: u64 = 570_000;

pub const ADVISOR_SHARE: f64 = 0.01;
pub const ADVISOR_MODEL: &str = "claude-fable-5-2";
pub const ADVISOR_INPUT: Curve = &[
    (0.0, 30_000.0),
    (0.1, 64_000.0),
    (0.5, 140_000.0),
    (0.9, 210_000.0),
    (1.0, 560_000.0),
];
pub const ADVISOR_OUTPUT: Curve = &[
    (0.0, 2_000.0),
    (0.1, 5_000.0),
    (0.5, 11_000.0),
    (0.9, 19_000.0),
    (1.0, 32_000.0),
];

pub const MAIN_MODELS: &[(&str, f64)] = &[
    ("claude-opus-5-5", 75.0),
    ("claude-fable-5-2", 12.0),
    ("claude-opus-5-6", 10.0),
    ("claude-sonnet-5-6", 2.0),
    ("claude-haiku-5-5", 1.0),
];
pub const SUBAGENT_MODELS: &[(&str, f64)] = &[
    ("claude-opus-5-5", 90.0),
    ("claude-sonnet-5-5", 5.0),
    ("claude-opus-5-6", 3.0),
    ("claude-haiku-5-5", 1.0),
    ("claude-sonnet-5-6", 1.0),
];
pub const SUBAGENT_KEEPS_SESSION_MODEL: f64 = 0.2;
pub const EFFORTS: &[(&str, f64)] = &[("high", 55.0), ("medium", 32.0), ("xhigh", 12.5), ("low", 0.5)];
pub const ENTRYPOINTS: &[(&str, f64)] = &[("cli", 90.0), ("sdk-cli", 9.5), ("claude-desktop", 0.5)];
pub const PROMPTS_FROM: &[(Option<StartedBy>, f64)] = &[
    (Some(StartedBy::Person), 30.0),
    (Some(StartedBy::Task), 40.0),
    (None, 25.0),
    (Some(StartedBy::Sdk), 5.0),
];
pub const TURNS_WITH_A_DURATION: f64 = 0.5;

pub const TURNS_WITH_A_SKILL: f64 = 0.35;
pub const SKILLS: &[(&str, f64)] = &[
    ("release-notes", 35.0),
    ("review-changes", 30.0),
    ("plan-work", 15.0),
    ("tidy-imports", 9.0),
    ("write-docs", 4.0),
    ("triage-issues", 2.5),
    ("bench-run", 2.0),
    ("sql-check", 1.0),
    ("diagram", 0.5),
    ("changelog", 0.5),
    ("pair-up", 0.5),
];

/// Seconds between the starts of messages in a turn, by bucket. Waiting for tools to finish lengthens some gaps, so
/// the long ones come out more often than they are weighted here.
pub const MESSAGE_GAPS: &[((f64, f64), f64)] = &[
    ((0.3, 1.0), 0.5),
    ((1.0, 5.0), 57.0),
    ((5.0, 15.0), 29.0),
    ((15.0, 60.0), 10.0),
    ((60.0, 300.0), 3.0),
    ((300.0, 3_600.0), 0.5),
    ((3_600.0, 16_000.0), 0.1),
];
/// Subagents don't wait for a person, so their gaps are shorter.
pub const SUBAGENT_GAP_SCALE: f64 = 0.3;
pub const TURN_GAPS: Curve = &[
    (0.0, 2.0),
    (0.1, 5.0),
    (0.5, 20.0),
    (0.9, 300.0),
    (0.99, 3_600.0),
    (1.0, 14_000.0),
];

pub const HOUR_WEIGHTS: &[(i64, f64)] = &[
    (8, 4.0),
    (9, 10.0),
    (10, 13.0),
    (11, 13.0),
    (12, 7.0),
    (13, 9.0),
    (14, 12.0),
    (15, 12.0),
    (16, 10.0),
    (17, 6.0),
    (18, 2.0),
    (19, 1.0),
    (20, 1.0),
];
/// From Monday.
pub const WEEKDAY_WEIGHTS: [f64; 7] = [18.0, 20.0, 20.0, 19.0, 17.0, 3.0, 3.0];

/// The share of sessions in each project, largest first.
pub const PROJECT_WEIGHTS: &[f64] = &[
    75.0, 7.0, 4.0, 3.0, 2.0, 1.5, 1.5, 1.0, 1.0, 1.0, 1.0, 0.5, 0.5, 0.5, 0.5,
];
pub const DIRECTORIES: Curve = &[(0.0, 1.0), (0.5, 1.0), (0.9, 7.0), (0.99, 16.0), (1.0, 20.0)];
pub const BRANCHES: Curve = &[(0.0, 1.0), (0.5, 1.0), (0.9, 4.0), (0.99, 8.0), (1.0, 15.0)];

pub const COMPACTING_MAIN_MESSAGES: usize = 100;
pub const LONG_MAIN_THREADS_THAT_COMPACT: f64 = 0.3;
pub const COMPACTING_SUBAGENT_MESSAGES: usize = 50;
pub const LONG_SUBAGENT_THREADS_THAT_COMPACT: f64 = 0.06;
pub const COMPACTIONS: &[(usize, f64)] = &[(1, 60.0), (2, 25.0), (4, 15.0)];
pub const AUTOMATIC_COMPACTIONS: f64 = 0.6;
pub const TOKENS_AFTER_COMPACTION: Curve = &[(0.0, 10_000.0), (0.1, 15_000.0), (0.5, 35_000.0), (1.0, 60_000.0)];
pub const COMPACTION_MS: Curve = &[(0.0, 20.0), (0.5, 70.0), (0.6, 100.0), (0.9, 67_000.0), (1.0, 79_000.0)];

pub struct ToolProfile {
    /// `mcp` stands for any tool of an MCP server.
    pub name: &'static str,
    pub kind: ToolKind,
    pub calls: f64,
    pub failure_percent: f64,
    pub exact_percent: f64,
    pub milliseconds: Curve,
    pub input_bytes: Curve,
    pub result_bytes: Curve,
}

macro_rules! curve {
    ($min:literal, $p10:literal, $p50:literal, $p90:literal, $p99:literal, $max:literal) => {
        &[
            (0.0, $min as f64),
            (0.1, $p10 as f64),
            (0.5, $p50 as f64),
            (0.9, $p90 as f64),
            (0.99, $p99 as f64),
            (1.0, $max as f64),
        ]
    };
}

const OTHER_MS: Curve = curve!(5, 50, 400, 11_000, 180_000, 600_000);
const OTHER_INPUT: Curve = curve!(10, 110, 270, 1_700, 14_000, 20_000);
const OTHER_RESULT: Curve = curve!(20, 110, 500, 3_000, 20_000, 60_000);
const RARE: f64 = 0.05;
/// Only a main thread asks its user questions, so it asks this much more often than the share of all calls.
pub const MAIN_ASKS_MORE: f64 = 3.0;

const fn other(name: &'static str, kind: ToolKind, calls: f64) -> ToolProfile {
    ToolProfile {
        name,
        kind,
        calls,
        failure_percent: 0.0,
        exact_percent: 0.0,
        milliseconds: OTHER_MS,
        input_bytes: OTHER_INPUT,
        result_bytes: OTHER_RESULT,
    }
}

pub const SHELL: ToolProfile = ToolProfile {
    name: "Bash",
    kind: ToolKind::Shell,
    calls: 76.0,
    failure_percent: 2.0,
    exact_percent: 7.5,
    milliseconds: curve!(30, 190, 570, 12_000, 180_000, 980_000),
    input_bytes: curve!(20, 150, 280, 890, 8_700, 74_000),
    result_bytes: curve!(1, 130, 2_000, 12_000, 26_000, 30_000),
};

pub const TOOLS: &[ToolProfile] = &[
    SHELL,
    ToolProfile {
        name: "Read",
        kind: ToolKind::FileRead,
        calls: 8.5,
        failure_percent: 0.5,
        exact_percent: 0.0,
        milliseconds: curve!(5, 10, 30, 130, 27_000, 110_000),
        input_bytes: curve!(50, 69, 100, 150, 170, 190),
        result_bytes: curve!(100, 1_800, 9_700, 100_000, 490_000, 670_000),
    },
    ToolProfile {
        name: "Grep",
        kind: ToolKind::Search,
        calls: 2.5,
        failure_percent: 0.5,
        exact_percent: 0.0,
        milliseconds: curve!(10, 40, 60, 200, 1_800, 16_000),
        input_bytes: curve!(60, 110, 150, 210, 330, 420),
        result_bytes: curve!(10, 110, 1_500, 7_200, 17_000, 19_000),
    },
    ToolProfile {
        name: "Edit",
        kind: ToolKind::FileEdit,
        calls: 2.5,
        failure_percent: 0.5,
        exact_percent: 2.5,
        milliseconds: curve!(10, 30, 50, 230, 3_500, 6_800),
        input_bytes: curve!(150, 270, 510, 1_300, 3_800, 5_200),
        result_bytes: curve!(80, 110, 120, 200, 660, 1_400),
    },
    ToolProfile {
        name: "Write",
        kind: ToolKind::FileEdit,
        calls: 2.5,
        failure_percent: 2.5,
        exact_percent: 13.0,
        milliseconds: curve!(10, 40, 80, 420, 6_300, 27_000),
        input_bytes: curve!(200, 2_100, 5_700, 24_000, 67_000, 91_000),
        result_bytes: curve!(100, 120, 190, 210, 250, 260),
    },
    ToolProfile {
        name: "StructuredOutput",
        kind: ToolKind::Other,
        calls: 2.0,
        failure_percent: 0.5,
        exact_percent: 0.0,
        milliseconds: curve!(5, 10, 40, 80, 240, 730),
        input_bytes: curve!(10, 15, 2_000, 9_400, 21_000, 24_000),
        result_bytes: curve!(39, 39, 39, 39, 39, 140),
    },
    ToolProfile {
        name: "SendMessage",
        kind: ToolKind::Other,
        calls: 1.5,
        failure_percent: 0.0,
        exact_percent: 0.0,
        milliseconds: curve!(10, 30, 190, 8_100, 31_000, 120_000),
        input_bytes: curve!(100, 470, 1_400, 5_400, 11_000, 14_000),
        result_bytes: curve!(100, 120, 460, 610, 630, 740),
    },
    ToolProfile {
        name: "AskUserQuestion",
        kind: ToolKind::Question,
        calls: 1.0,
        failure_percent: 0.0,
        exact_percent: 0.0,
        milliseconds: curve!(5_000, 13_000, 73_000, 800_000, 7_200_000, 15_000_000),
        input_bytes: curve!(500, 980, 2_400, 4_800, 6_900, 7_600),
        result_bytes: curve!(300, 550, 1_200, 2_600, 4_800, 5_800),
    },
    ToolProfile {
        name: "mcp",
        kind: ToolKind::Mcp,
        calls: 0.5,
        failure_percent: 4.0,
        exact_percent: 3.0,
        milliseconds: curve!(10, 20, 2_700, 14_000, 36_000, 37_000),
        input_bytes: curve!(2, 17, 110, 240, 770, 800),
        result_bytes: curve!(10, 83, 360, 5_500, 11_000, 52_000),
    },
    ToolProfile {
        name: "Agent",
        kind: ToolKind::Subagent,
        calls: 0.5,
        failure_percent: 5.0,
        exact_percent: 0.0,
        milliseconds: curve!(50, 140, 3_200, 33_000, 69_000, 280_000),
        input_bytes: curve!(500, 1_100, 3_500, 7_400, 10_000, 14_000),
        result_bytes: curve!(200, 290, 310, 1_100, 2_900, 3_700),
    },
    ToolProfile {
        failure_percent: 3.0,
        exact_percent: 4.0,
        ..other("Monitor", ToolKind::Other, 0.5)
    },
    other("ToolSearch", ToolKind::Other, 0.5),
    ToolProfile {
        failure_percent: 3.5,
        exact_percent: 20.0,
        ..other("TaskStop", ToolKind::Other, 0.5)
    },
    ToolProfile {
        failure_percent: 2.0,
        exact_percent: 35.0,
        ..other("Workflow", ToolKind::Subagent, 0.5)
    },
    ToolProfile {
        exact_percent: 25.0,
        ..other("Skill", ToolKind::Other, 0.5)
    },
    other("WebFetch", ToolKind::Web, 0.5),
    other("SubagentHandback", ToolKind::Other, 0.5),
    ToolProfile {
        failure_percent: 3.5,
        ..other("Glob", ToolKind::Search, RARE)
    },
    other("TaskCreate", ToolKind::Other, RARE),
    other("WebSearch", ToolKind::Web, RARE),
    other("PushNotification", ToolKind::Other, RARE),
    other("CronCreate", ToolKind::Other, RARE),
    other("CronDelete", ToolKind::Other, RARE),
    other("ScheduleWakeup", ToolKind::Other, RARE),
];

/// Of failed calls, the share that were refused permission.
pub const DENIED_SHARE_OF_ERRORS: f64 = 0.35;
pub const UNFINISHED_CALLS: f64 = 0.0001;

/// Shell calls by rank of program: (how many programs, their share together).
pub const PROGRAM_SHARES: &[(usize, f64)] = &[
    (1, 20.0),
    (2, 30.0),
    (2, 20.0),
    (5, 20.0),
    (10, 6.0),
    (30, 3.5),
    (45, 0.5),
];

pub const PATH_SEEN_IN_SESSION: f64 = 0.45;
pub const PATH_SHARED_BETWEEN_SESSIONS: f64 = 0.07;

pub const SUBAGENT_TYPES: &[(&str, f64)] = &[
    ("workflow-finder", 25.0),
    ("workflow-checker", 20.0),
    ("workflow-fixer", 20.0),
    ("general-purpose", 10.0),
    ("workflow-judge", 7.5),
    ("web-fetch", 1.0),
    ("Explore", 0.5),
    ("fork", 0.5),
];
pub const TEAM_MEMBERS: f64 = 0.15;
pub const NESTED_SUBAGENTS: f64 = 0.005;
pub const SUBAGENTS_WITH_A_SPAWNING_CALL: f64 = 0.35;
/// Subagents in a directory of their own, most often a worktree.
pub const SUBAGENTS_ELSEWHERE: f64 = 0.4;

pub const SESSIONS_WITH_A_RECORDED_TOTAL: f64 = 0.75;
pub const RECORDED_TOTALS: &[(usize, f64)] = &[(1, 45.0), (2, 30.0), (3, 15.0), (4, 10.0)];
/// Background requests that no transcript shows.
pub const SESSIONS_WITH_UNSEEN_USAGE: f64 = 0.4;
pub const MOST_EXCESS_OF_RECORDED_TOTALS: f64 = 0.02;

pub const SESSIONS_WITH_CLIENT_REQUESTS: f64 = 0.125;
pub const CLIENT_REQUESTS: Curve = &[(0.0, 1.0), (0.5, 2.0), (0.9, 18.0), (1.0, 34.0)];

/// The tokens are those of each step.
pub struct RequestProfile {
    /// `None` for the model of the session.
    pub model: Option<&'static str>,
    pub milliseconds: Curve,
    pub input: Curve,
    pub cache_read: Curve,
    pub output: Curve,
    pub thinking: Curve,
}

const NO_TOKENS: Curve = &[(1.0, 0.0)];

pub const REQUEST_PROFILES: &[((RequestPurpose, RequestProfile), f64)] = &[
    (
        (
            RequestPurpose::WebFetch,
            RequestProfile {
                model: Some("claude-haiku-5-5"),
                milliseconds: &[
                    (0.0, 1_200.0),
                    (0.1, 1_900.0),
                    (0.5, 4_400.0),
                    (0.9, 11_000.0),
                    (1.0, 34_000.0),
                ],
                input: &[
                    (0.0, 280.0),
                    (0.1, 1_700.0),
                    (0.5, 7_100.0),
                    (0.9, 13_000.0),
                    (1.0, 42_000.0),
                ],
                cache_read: NO_TOKENS,
                output: &[
                    (0.0, 180.0),
                    (0.1, 340.0),
                    (0.5, 1_000.0),
                    (0.9, 2_700.0),
                    (1.0, 9_000.0),
                ],
                thinking: &[(0.0, 120.0), (0.1, 220.0), (0.5, 670.0), (0.9, 1_900.0), (1.0, 6_700.0)],
            },
        ),
        45.0,
    ),
    (
        (
            RequestPurpose::Compaction,
            RequestProfile {
                model: None,
                milliseconds: &[
                    (0.0, 39_000.0),
                    (0.1, 44_000.0),
                    (0.5, 57_000.0),
                    (0.9, 72_000.0),
                    (1.0, 83_000.0),
                ],
                input: &[
                    (0.0, 1_800.0),
                    (0.1, 2_000.0),
                    (0.5, 2_700.0),
                    (0.9, 14_000.0),
                    (1.0, 32_000.0),
                ],
                cache_read: &[
                    (0.0, 170_000.0),
                    (0.1, 320_000.0),
                    (0.5, 490_000.0),
                    (0.9, 520_000.0),
                    (1.0, 560_000.0),
                ],
                output: &[
                    (0.0, 4_900.0),
                    (0.1, 6_100.0),
                    (0.5, 7_400.0),
                    (0.9, 9_000.0),
                    (1.0, 12_000.0),
                ],
                thinking: &[(0.8, 0.0), (0.9, 730.0), (1.0, 1_900.0)],
            },
        ),
        30.0,
    ),
    (
        (
            RequestPurpose::WebSearch,
            RequestProfile {
                model: Some("claude-haiku-5-5"),
                milliseconds: &[
                    (0.0, 3_400.0),
                    (0.1, 4_100.0),
                    (0.5, 5_300.0),
                    (0.9, 6_800.0),
                    (1.0, 7_100.0),
                ],
                input: &[
                    (0.0, 2_900.0),
                    (0.5, 3_000.0),
                    (0.6, 10_000.0),
                    (0.9, 14_000.0),
                    (1.0, 24_000.0),
                ],
                cache_read: NO_TOKENS,
                output: &[(0.0, 280.0), (0.1, 350.0), (0.5, 500.0), (0.9, 700.0), (1.0, 750.0)],
                thinking: &[(0.0, 65.0), (0.1, 80.0), (0.5, 160.0), (0.9, 260.0), (1.0, 350.0)],
            },
        ),
        25.0,
    ),
];

pub const SECOND_SOURCE_SESSIONS: f64 = 0.08;
pub const FAST_CALLS: f64 = 0.005;
pub const REGIONAL_CALLS: f64 = 0.005;
pub const CALLS_WITH_WEB_SEARCHES: f64 = 0.002;
pub const UNPRICED_MESSAGES: f64 = 0.003;
pub const UNPRICED_MODEL: &str = "claude-preview-0";
pub const MESSAGES_WITHOUT_USAGE: f64 = 0.000_05;
