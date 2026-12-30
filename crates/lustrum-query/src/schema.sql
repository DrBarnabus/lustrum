-- IDs, times and amounts are those of the SQLite database. Tables have no keys, because their indexes would have to be
-- kept in memory and in the file. Rows are replaced by key instead.

CREATE TABLE copy_state (
    schema_version UINTEGER NOT NULL,
    layout VARCHAR NOT NULL,
    write_run BIGINT,
    change_number BIGINT NOT NULL
);

CREATE TABLE source (id BIGINT NOT NULL, name VARCHAR NOT NULL);

CREATE TABLE project (
    id BIGINT NOT NULL,
    root_path VARCHAR NOT NULL,
    host VARCHAR NOT NULL,
    display_name VARCHAR NOT NULL
);

-- The name is NULL for recorded totals that name no model.
CREATE TABLE model (id BIGINT NOT NULL, name VARCHAR);

CREATE TABLE tool (id BIGINT NOT NULL, name VARCHAR NOT NULL, kind VARCHAR NOT NULL, mcp_server VARCHAR);

CREATE TABLE descriptor (id BIGINT NOT NULL, value VARCHAR NOT NULL);

CREATE TABLE location (id BIGINT NOT NULL, host VARCHAR NOT NULL, branch VARCHAR NOT NULL, worktree VARCHAR);

CREATE TABLE session (
    id BIGINT NOT NULL,
    agent_type VARCHAR NOT NULL,
    external_id VARCHAR NOT NULL,
    project_id BIGINT,
    title VARCHAR,
    first_event_at BIGINT,
    last_event_at BIGINT
);

CREATE TABLE thread (
    id BIGINT NOT NULL,
    session_id BIGINT NOT NULL,
    -- Empty for the main thread.
    external_id VARCHAR NOT NULL,
    is_main BOOLEAN NOT NULL,
    subagent_type VARCHAR,
    parent_thread_id BIGINT
);

CREATE TABLE turn (id BIGINT NOT NULL, session_id BIGINT NOT NULL, thread_id BIGINT NOT NULL, started_at BIGINT);

CREATE TABLE turn_span (
    turn_id BIGINT NOT NULL,
    external_id VARCHAR NOT NULL,
    session_id BIGINT NOT NULL,
    thread_id BIGINT NOT NULL,
    ended_at BIGINT NOT NULL,
    duration_ms BIGINT NOT NULL
);

-- Client requests are left out.
CREATE TABLE message (
    id BIGINT NOT NULL,
    session_id BIGINT NOT NULL,
    thread_id BIGINT NOT NULL,
    turn_id BIGINT,
    location_id BIGINT,
    source_id BIGINT NOT NULL,
    skill_id BIGINT,
    occurred_at BIGINT NOT NULL,
    ended_at BIGINT NOT NULL
);

-- Withdrawn calls are left out. The message of a call that a client request made isn't in this copy.
CREATE TABLE model_call (
    message_id BIGINT NOT NULL,
    position BIGINT NOT NULL,
    session_id BIGINT NOT NULL,
    thread_id BIGINT NOT NULL,
    location_id BIGINT,
    source_id BIGINT NOT NULL,
    skill_id BIGINT,
    occurred_at BIGINT NOT NULL,
    -- False if an advisor or a client request made it.
    is_step_of_message BOOLEAN NOT NULL,
    model_id BIGINT,
    input_tokens BIGINT NOT NULL,
    output_tokens BIGINT NOT NULL,
    -- Already counted in output_tokens.
    thinking_tokens BIGINT,
    cache_read_tokens BIGINT NOT NULL,
    cache_write_5m_tokens BIGINT NOT NULL,
    cache_write_1h_tokens BIGINT NOT NULL,
    -- NULL means unpriced, never free.
    cost_nanodollars BIGINT
);

-- Calls that were only mentioned, such as by a result, are left out until the call itself is seen.
CREATE TABLE tool_call (
    id BIGINT NOT NULL,
    external_id VARCHAR NOT NULL,
    message_id BIGINT NOT NULL,
    session_id BIGINT NOT NULL,
    thread_id BIGINT NOT NULL,
    turn_id BIGINT,
    location_id BIGINT,
    source_id BIGINT NOT NULL,
    skill_id BIGINT,
    tool_id BIGINT NOT NULL,
    descriptor_id BIGINT,
    started_at BIGINT NOT NULL,
    has_exact_start BOOLEAN NOT NULL,
    ended_at BIGINT,
    outcome VARCHAR,
    result_bytes BIGINT
);

CREATE TABLE compaction (
    thread_id BIGINT NOT NULL,
    external_id VARCHAR NOT NULL,
    session_id BIGINT NOT NULL,
    occurred_at BIGINT NOT NULL,
    triggered_by VARCHAR,
    tokens_before BIGINT,
    tokens_after BIGINT
);

-- Every record is here. Only the rows of a session's newest record are its current total.
CREATE TABLE recorded_total (
    session_id BIGINT NOT NULL,
    source_item_id BIGINT NOT NULL,
    source_position BIGINT NOT NULL,
    model_id BIGINT NOT NULL,
    latest_message_at BIGINT,
    cost_nanodollars BIGINT
);
