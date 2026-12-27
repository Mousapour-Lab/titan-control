CREATE INDEX IF NOT EXISTS titan_history_hardware_time
    ON titan_history_hardware_samples(captured_at_ms, id);

CREATE INDEX IF NOT EXISTS titan_history_sensor_metric_time
    ON titan_history_sensor_history(sensor_id, captured_at_ms, id);

CREATE INDEX IF NOT EXISTS titan_history_sensor_time
    ON titan_history_sensor_history(captured_at_ms, id);

CREATE INDEX IF NOT EXISTS titan_history_dns_session_time
    ON titan_history_dns_sessions(started_at_ms, id);

CREATE INDEX IF NOT EXISTS titan_history_dns_results_session
    ON titan_history_dns_results(session_id, id);

CREATE INDEX IF NOT EXISTS titan_history_game_session_time
    ON titan_history_game_sessions(started_at_ms, id);

CREATE INDEX IF NOT EXISTS titan_history_performance_time
    ON titan_history_performance_sessions(started_at_ms, id);

CREATE INDEX IF NOT EXISTS titan_history_performance_game
    ON titan_history_performance_sessions(game_session_id, started_at_ms);

CREATE INDEX IF NOT EXISTS titan_history_recording_time
    ON titan_history_recordings(started_at_ms, id);

CREATE INDEX IF NOT EXISTS titan_history_event_time
    ON titan_history_application_events(occurred_at_ms, id);

CREATE INDEX IF NOT EXISTS titan_history_event_level_time
    ON titan_history_application_events(level, occurred_at_ms, id);
