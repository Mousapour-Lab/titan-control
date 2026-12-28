CREATE TABLE IF NOT EXISTS titan_history_hardware_samples (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    captured_at_ms  INTEGER NOT NULL,
    source          TEXT NOT NULL,
    summary         TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS titan_history_sensor_history (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    sample_id       INTEGER NOT NULL
                    REFERENCES titan_history_hardware_samples(id) ON DELETE CASCADE,
    captured_at_ms  INTEGER NOT NULL,
    device_id       TEXT NOT NULL,
    sensor_id       TEXT NOT NULL,
    display_name    TEXT NOT NULL,
    value           REAL,
    unit            TEXT NOT NULL CHECK (
                        unit IN ('percent', 'bytes', 'celsius', 'megahertz', 'watts', 'rpm')
                    ),
    source          TEXT NOT NULL,
    status          TEXT NOT NULL CHECK (
                        status IN ('valid', 'stale', 'unsupported', 'unavailable', 'error')
                    ),
    status_detail   TEXT,
    CHECK (
        (status IN ('valid', 'stale') AND value IS NOT NULL) OR
        (status NOT IN ('valid', 'stale') AND value IS NULL)
    ),
    UNIQUE(sample_id, device_id, sensor_id)
);

CREATE TABLE IF NOT EXISTS titan_history_dns_sessions (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    profile_id        TEXT NOT NULL,
    started_at_ms     INTEGER NOT NULL,
    completed_at_ms   INTEGER NOT NULL CHECK (completed_at_ms >= started_at_ms),
    status            TEXT NOT NULL CHECK (status IN ('completed', 'cancelled', 'failed')),
    scheduled_probes  INTEGER NOT NULL CHECK (scheduled_probes >= 0),
    attempted_probes  INTEGER NOT NULL CHECK (
                          attempted_probes >= 0 AND attempted_probes <= scheduled_probes
                      ),
    note              TEXT
);

CREATE TABLE IF NOT EXISTS titan_history_dns_results (
    id                       INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id               INTEGER NOT NULL
                             REFERENCES titan_history_dns_sessions(id) ON DELETE CASCADE,
    endpoint_id              TEXT NOT NULL,
    provider                 TEXT NOT NULL,
    variant                  TEXT NOT NULL,
    address                  TEXT NOT NULL,
    scheduled_probes         INTEGER NOT NULL CHECK (scheduled_probes >= 0),
    valid_responses          INTEGER NOT NULL CHECK (
                                 valid_responses >= 0 AND valid_responses <= scheduled_probes
                             ),
    median_response_ms       REAL CHECK (median_response_ms IS NULL OR median_response_ms >= 0),
    p95_response_ms          REAL CHECK (p95_response_ms IS NULL OR p95_response_ms >= 0),
    response_rate_pct        REAL CHECK (
                                 response_rate_pct IS NULL OR
                                 response_rate_pct BETWEEN 0 AND 100
                             ),
    timeout_rate_pct         REAL CHECK (
                                 timeout_rate_pct IS NULL OR
                                 timeout_rate_pct BETWEEN 0 AND 100
                             ),
    stability_pct            REAL CHECK (
                                 stability_pct IS NULL OR stability_pct BETWEEN 0 AND 100
                             ),
    eligible_for_shortlist   INTEGER NOT NULL CHECK (eligible_for_shortlist IN (0, 1)),
    note                     TEXT,
    UNIQUE(session_id, endpoint_id)
);

CREATE TABLE IF NOT EXISTS titan_history_game_sessions (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    game_key          TEXT NOT NULL,
    display_name      TEXT NOT NULL,
    executable_name   TEXT,
    detection_method  TEXT NOT NULL,
    started_at_ms     INTEGER NOT NULL,
    ended_at_ms       INTEGER CHECK (ended_at_ms IS NULL OR ended_at_ms >= started_at_ms)
);

CREATE TABLE IF NOT EXISTS titan_history_performance_sessions (
    id                   INTEGER PRIMARY KEY AUTOINCREMENT,
    game_session_id      INTEGER
                         REFERENCES titan_history_game_sessions(id) ON DELETE SET NULL,
    started_at_ms        INTEGER NOT NULL,
    ended_at_ms          INTEGER CHECK (ended_at_ms IS NULL OR ended_at_ms >= started_at_ms),
    provider             TEXT NOT NULL,
    status               TEXT NOT NULL CHECK (
                             status IN ('completed', 'interrupted', 'unsupported', 'error')
                         ),
    frame_count          INTEGER CHECK (frame_count IS NULL OR frame_count >= 0),
    average_fps          REAL CHECK (average_fps IS NULL OR average_fps >= 0),
    one_percent_low_fps  REAL CHECK (one_percent_low_fps IS NULL OR one_percent_low_fps >= 0),
    frame_time_p95_ms    REAL CHECK (frame_time_p95_ms IS NULL OR frame_time_p95_ms >= 0),
    note                 TEXT
);

CREATE TABLE IF NOT EXISTS titan_history_recordings (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    started_at_ms   INTEGER NOT NULL,
    ended_at_ms     INTEGER CHECK (ended_at_ms IS NULL OR ended_at_ms >= started_at_ms),
    status          TEXT NOT NULL CHECK (status IN ('completed', 'failed', 'interrupted')),
    output_path     TEXT,
    file_size_bytes INTEGER CHECK (file_size_bytes IS NULL OR file_size_bytes >= 0),
    duration_ms     INTEGER CHECK (duration_ms IS NULL OR duration_ms >= 0),
    width           INTEGER CHECK (width IS NULL OR width > 0),
    height          INTEGER CHECK (height IS NULL OR height > 0),
    nominal_fps     REAL CHECK (nominal_fps IS NULL OR nominal_fps >= 0),
    video_codec     TEXT,
    error           TEXT,
    CHECK ((width IS NULL AND height IS NULL) OR (width IS NOT NULL AND height IS NOT NULL))
);

CREATE TABLE IF NOT EXISTS titan_history_application_events (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    occurred_at_ms INTEGER NOT NULL,
    level         TEXT NOT NULL CHECK (level IN ('trace', 'debug', 'info', 'warn', 'error')),
    category      TEXT NOT NULL,
    message       TEXT NOT NULL,
    context_text  TEXT
);
