PRAGMA application_id = 0x4C737472;

-- Readings, last positions, and parser versions outside source_item only decide how a later description is combined
-- with a row. Changing them alone doesn't raise its change number.

CREATE TABLE meta (
    key TEXT PRIMARY KEY,
    value ANY NOT NULL
) STRICT, WITHOUT ROWID;

-- One row for each time the database was opened and then changed. A restored backup lacks the rows added since, or has
-- others in their place, so whoever copied changes from it can tell that they no longer belong to it.
CREATE TABLE write_run (
    id INTEGER PRIMARY KEY,
    random_id INTEGER NOT NULL UNIQUE DEFAULT (random()),
    -- The last one given out before this run, and so the last one of the run before.
    previous_change_number INTEGER NOT NULL,
    -- When the latest change of this run was stored.
    changed_at INTEGER NOT NULL
) STRICT;

CREATE TABLE source (
    id INTEGER PRIMARY KEY,
    change_number INTEGER NOT NULL,
    name TEXT NOT NULL UNIQUE,
    path TEXT NOT NULL,
    agent_type TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('auto', 'watch', 'poll')),
    state TEXT NOT NULL CHECK (state IN ('online', 'offline'))
) STRICT;

CREATE TABLE source_item (
    id INTEGER PRIMARY KEY,
    change_number INTEGER NOT NULL,
    source_id INTEGER NOT NULL REFERENCES source (id),
    name TEXT NOT NULL,
    checkpoint BLOB,
    reading INTEGER NOT NULL,
    -- The newest that has read the item.
    parser_version INTEGER NOT NULL,
    expired INTEGER NOT NULL DEFAULT 0 CHECK (expired IN (0, 1)),
    UNIQUE (source_id, name)
) STRICT;

CREATE TABLE project (
    id INTEGER PRIMARY KEY,
    change_number INTEGER NOT NULL,
    root_path TEXT NOT NULL,
    -- Empty for this machine, because a unique key treats every NULL as different.
    host TEXT NOT NULL,
    display_name TEXT NOT NULL,
    parser_version INTEGER NOT NULL,
    UNIQUE (root_path, host)
) STRICT;

CREATE TABLE model (
    id INTEGER PRIMARY KEY,
    change_number INTEGER NOT NULL,
    -- Empty for the part of a recorded total that names no model, because a primary key can't hold a NULL.
    name TEXT NOT NULL UNIQUE
) STRICT;

CREATE TABLE tool (
    id INTEGER PRIMARY KEY,
    change_number INTEGER NOT NULL,
    name TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL
        CHECK (kind IN ('shell', 'file_read', 'file_edit', 'search', 'web', 'mcp', 'question', 'subagent', 'other')),
    mcp_server TEXT,
    parser_version INTEGER NOT NULL
) STRICT;

CREATE TABLE descriptor (
    id INTEGER PRIMARY KEY,
    change_number INTEGER NOT NULL,
    value TEXT NOT NULL UNIQUE
) STRICT;

CREATE TABLE location (
    id INTEGER PRIMARY KEY,
    change_number INTEGER NOT NULL,
    -- Empty for this machine, because a unique key treats every NULL as different.
    host TEXT NOT NULL,
    directory TEXT NOT NULL,
    -- Empty when there is no branch, for the same reason.
    branch TEXT NOT NULL,
    worktree TEXT,
    parser_version INTEGER NOT NULL,
    UNIQUE (directory, branch, host)
) STRICT;

-- A NULL price means the rate isn't known, never that it is free.
CREATE TABLE price (
    id INTEGER PRIMARY KEY,
    change_number INTEGER NOT NULL,
    model_id INTEGER NOT NULL REFERENCES model (id),
    starts_at INTEGER NOT NULL,
    origin TEXT NOT NULL CHECK (origin IN ('bundled', 'downloaded', 'override')),
    withdrawn INTEGER NOT NULL DEFAULT 0 CHECK (withdrawn IN (0, 1)),
    input_nanodollars_per_million INTEGER NOT NULL,
    output_nanodollars_per_million INTEGER NOT NULL,
    cache_read_nanodollars_per_million INTEGER,
    cache_write_5m_nanodollars_per_million INTEGER,
    cache_write_1h_nanodollars_per_million INTEGER,
    web_search_nanodollars INTEGER,
    long_context_threshold_tokens INTEGER,
    long_input_nanodollars_per_million INTEGER,
    long_output_nanodollars_per_million INTEGER,
    long_cache_read_nanodollars_per_million INTEGER,
    long_cache_write_5m_nanodollars_per_million INTEGER,
    long_cache_write_1h_nanodollars_per_million INTEGER,
    UNIQUE (model_id, starts_at, origin),
    CHECK ((long_context_threshold_tokens IS NULL) = (long_input_nanodollars_per_million IS NULL)),
    CHECK ((long_context_threshold_tokens IS NULL) = (long_output_nanodollars_per_million IS NULL))
) STRICT;

CREATE TABLE price_multiplier (
    price_id INTEGER NOT NULL REFERENCES price (id),
    applies_to TEXT NOT NULL CHECK (applies_to IN ('speed', 'inference_region')),
    value TEXT NOT NULL,
    change_number INTEGER NOT NULL,
    multiplier_millionths INTEGER NOT NULL,
    withdrawn INTEGER NOT NULL DEFAULT 0 CHECK (withdrawn IN (0, 1)),
    PRIMARY KEY (price_id, applies_to, value)
) STRICT, WITHOUT ROWID;

-- How looking for newer prices went. It has one row, or none before the first time.
CREATE TABLE price_check (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    -- The last time that it succeeded, and the last time that it brought other prices than before.
    checked_at INTEGER,
    changed_at INTEGER,
    -- NULL unless it failed the last time.
    failed_at INTEGER,
    failure TEXT,
    CHECK ((failed_at IS NULL) = (failure IS NULL))
) STRICT;

-- The models that kept the price they had the last time that it succeeded, because the listed one can't be right.
CREATE TABLE skipped_price (
    model_name TEXT PRIMARY KEY
) STRICT, WITHOUT ROWID;

CREATE TABLE session (
    id INTEGER PRIMARY KEY,
    change_number INTEGER NOT NULL,
    agent_type TEXT NOT NULL,
    external_id TEXT NOT NULL,
    project_id INTEGER REFERENCES project (id),
    start_directory TEXT,
    title TEXT,
    client_version TEXT,
    entrypoint TEXT,
    first_event_at INTEGER,
    last_event_at INTEGER,
    -- The ID comes first, so that a session can be found by it alone.
    UNIQUE (external_id, agent_type)
) STRICT;

-- What one source item says about a session, kept so that the session is the same whichever item is read first.
CREATE TABLE session_part (
    session_id INTEGER NOT NULL REFERENCES session (id),
    source_item_id INTEGER NOT NULL REFERENCES source_item (id),
    -- Whether it is where the session's main thread is kept, even if another item owns every message in it.
    holds_main_thread INTEGER NOT NULL CHECK (holds_main_thread IN (0, 1)),
    reading INTEGER NOT NULL,
    last_position INTEGER NOT NULL,
    first_event_at INTEGER,
    last_event_at INTEGER,
    project_id INTEGER REFERENCES project (id),
    start_directory TEXT,
    entrypoint TEXT,
    title TEXT,
    client_version TEXT,
    PRIMARY KEY (session_id, source_item_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE thread (
    id INTEGER PRIMARY KEY,
    change_number INTEGER NOT NULL,
    session_id INTEGER NOT NULL REFERENCES session (id),
    -- Empty for the main thread, because a unique key treats every NULL as different.
    external_id TEXT NOT NULL,
    subagent_type TEXT,
    model_id INTEGER REFERENCES model (id),
    effort TEXT,
    depth INTEGER,
    parent_thread_id INTEGER REFERENCES thread (id),
    spawning_tool_call_id INTEGER REFERENCES tool_call (id),
    -- Kept for each value, because different source items know different ones.
    subagent_type_parser_version INTEGER,
    model_parser_version INTEGER,
    effort_parser_version INTEGER,
    depth_parser_version INTEGER,
    -- NULL for a parent that was described together with the call, whose version then counts for both.
    parent_parser_version INTEGER,
    spawning_parser_version INTEGER,
    UNIQUE (session_id, external_id)
) STRICT;

CREATE TABLE turn (
    id INTEGER PRIMARY KEY,
    change_number INTEGER NOT NULL,
    thread_id INTEGER NOT NULL REFERENCES thread (id),
    external_id TEXT NOT NULL,
    started_at INTEGER,
    started_by TEXT CHECK (started_by IN ('person', 'sdk', 'task', 'agent', 'schedule', 'client')),
    parser_version INTEGER NOT NULL DEFAULT 0,
    UNIQUE (thread_id, external_id)
) STRICT;

CREATE TABLE turn_span (
    turn_id INTEGER NOT NULL REFERENCES turn (id),
    external_id TEXT NOT NULL,
    change_number INTEGER NOT NULL,
    ended_at INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    parser_version INTEGER NOT NULL,
    PRIMARY KEY (turn_id, external_id)
) STRICT, WITHOUT ROWID;

-- Also holds client requests, which are the rows with a purpose. They are no messages, and count only as usage.
CREATE TABLE message (
    id INTEGER PRIMARY KEY,
    change_number INTEGER NOT NULL,
    external_id TEXT NOT NULL UNIQUE,
    thread_id INTEGER NOT NULL REFERENCES thread (id),
    turn_id INTEGER REFERENCES turn (id),
    location_id INTEGER REFERENCES location (id),
    occurred_at INTEGER NOT NULL,
    ended_at INTEGER NOT NULL,
    stop_reason TEXT,
    skill_id INTEGER REFERENCES descriptor (id),
    effort TEXT,
    context_tokens INTEGER,
    source_item_id INTEGER NOT NULL REFERENCES source_item (id),
    source_position INTEGER NOT NULL,
    last_source_position INTEGER NOT NULL,
    -- Negative once the item expired and came back with other content.
    reading INTEGER NOT NULL,
    purpose TEXT CHECK (purpose IN ('compaction', 'web_fetch', 'web_search', 'other')),
    -- What the turn of a client request is called on the main thread of its session, whatever its own thread is. It has
    -- no turn_id, because there may be no such turn.
    request_turn TEXT,
    CHECK (purpose IS NOT NULL OR request_turn IS NULL),
    CHECK (purpose IS NULL OR turn_id IS NULL)
) STRICT;

-- One row per internal step, so that each step can be priced again from its own input size.
CREATE TABLE model_call (
    message_id INTEGER NOT NULL REFERENCES message (id),
    position INTEGER NOT NULL,
    change_number INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('message', 'advisor')),
    model_id INTEGER REFERENCES model (id),
    speed TEXT,
    inference_region TEXT,
    web_searches INTEGER NOT NULL,
    input_tokens INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    -- Already counted in output_tokens.
    thinking_tokens INTEGER,
    cache_read_tokens INTEGER NOT NULL,
    cache_write_5m_tokens INTEGER NOT NULL,
    cache_write_1h_tokens INTEGER NOT NULL,
    cost_nanodollars INTEGER,
    price_id INTEGER REFERENCES price (id),
    -- The message turned out not to have this call. Its numbers are zero, but it must not be counted as a call.
    withdrawn INTEGER NOT NULL DEFAULT 0 CHECK (withdrawn IN (0, 1)),
    PRIMARY KEY (message_id, position),
    CHECK ((cost_nanodollars IS NULL) = (price_id IS NULL)),
    CHECK (model_id IS NOT NULL OR price_id IS NULL)
) STRICT, WITHOUT ROWID;

-- The message and tool are NULL while only the call's ID, start or result has been seen.
CREATE TABLE tool_call (
    id INTEGER PRIMARY KEY,
    change_number INTEGER NOT NULL,
    external_id TEXT NOT NULL UNIQUE,
    message_id INTEGER REFERENCES message (id),
    tool_id INTEGER REFERENCES tool (id),
    descriptor_id INTEGER REFERENCES descriptor (id),
    called_at INTEGER,
    started_at INTEGER,
    ended_at INTEGER,
    timing_source TEXT CHECK (timing_source IN ('exact', 'derived')),
    outcome TEXT CHECK (outcome IN ('succeeded', 'failed', 'denied')),
    input_bytes INTEGER,
    result_bytes INTEGER,
    source_item_id INTEGER REFERENCES source_item (id),
    source_position INTEGER,
    start_parser_version INTEGER NOT NULL DEFAULT 0,
    result_parser_version INTEGER NOT NULL DEFAULT 0,
    CHECK ((message_id IS NULL) = (tool_id IS NULL)),
    CHECK ((message_id IS NULL) = (called_at IS NULL)),
    CHECK ((started_at IS NULL) = (timing_source IS NULL)),
    CHECK ((source_item_id IS NULL) = (source_position IS NULL))
) STRICT;

CREATE TABLE compaction (
    thread_id INTEGER NOT NULL REFERENCES thread (id),
    external_id TEXT NOT NULL,
    change_number INTEGER NOT NULL,
    occurred_at INTEGER NOT NULL,
    triggered_by TEXT,
    tokens_before INTEGER,
    tokens_after INTEGER,
    duration_ms INTEGER,
    parser_version INTEGER NOT NULL,
    PRIMARY KEY (thread_id, external_id)
) STRICT, WITHOUT ROWID;

-- Every record is kept. Only the rows of a session's newest record are its current total.
CREATE TABLE recorded_total (
    session_id INTEGER NOT NULL REFERENCES session (id),
    source_item_id INTEGER NOT NULL REFERENCES source_item (id),
    source_position INTEGER NOT NULL,
    model_id INTEGER NOT NULL REFERENCES model (id),
    change_number INTEGER NOT NULL,
    latest_message_at INTEGER,
    web_searches INTEGER NOT NULL,
    input_tokens INTEGER NOT NULL,
    output_tokens INTEGER NOT NULL,
    -- Already counted in output_tokens.
    thinking_tokens INTEGER,
    cache_read_tokens INTEGER NOT NULL,
    cache_write_tokens INTEGER NOT NULL,
    -- Already counted in cache_write_tokens, and NULL when the record doesn't split it.
    cache_write_5m_tokens INTEGER,
    cache_write_1h_tokens INTEGER,
    cost_nanodollars INTEGER,
    PRIMARY KEY (session_id, source_item_id, source_position, model_id)
) STRICT, WITHOUT ROWID;

-- What the current reading of a source item had to skip. Rows of an older reading are deleted, which is safe because
-- nobody copies this table.
CREATE TABLE skipped (
    source_item_id INTEGER NOT NULL REFERENCES source_item (id),
    reason TEXT NOT NULL CHECK (reason IN ('malformed', 'unknown_type')),
    -- What is wrong with it, or what kind of thing has the type.
    detail TEXT NOT NULL,
    -- That of the type. Empty if it can't be told, because a primary key can't hold a NULL.
    name TEXT NOT NULL,
    times INTEGER NOT NULL,
    -- What is described again up to here has been counted.
    last_position INTEGER NOT NULL,
    PRIMARY KEY (source_item_id, reason, detail, name),
    CHECK (reason = 'unknown_type' OR name = '')
) STRICT, WITHOUT ROWID;

CREATE INDEX source_item_by_change ON source_item (change_number);
CREATE INDEX descriptor_by_change ON descriptor (change_number);
CREATE INDEX location_by_change ON location (change_number);
CREATE INDEX session_by_change ON session (change_number);
CREATE INDEX thread_by_change ON thread (change_number);
CREATE INDEX turn_by_change ON turn (change_number);
CREATE INDEX turn_span_by_change ON turn_span (change_number);
CREATE INDEX message_by_change ON message (change_number);
CREATE INDEX model_call_by_change ON model_call (change_number);
CREATE INDEX tool_call_by_change ON tool_call (change_number);
CREATE INDEX compaction_by_change ON compaction (change_number);
CREATE INDEX recorded_total_by_change ON recorded_total (change_number);

CREATE INDEX client_request ON message (id) WHERE purpose IS NOT NULL;
CREATE INDEX message_by_thread ON message (thread_id, occurred_at);
CREATE INDEX tool_call_by_message ON tool_call (message_id);
CREATE INDEX session_part_by_item ON session_part (source_item_id);
