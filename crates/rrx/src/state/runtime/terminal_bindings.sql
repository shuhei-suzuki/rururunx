CREATE TABLE terminal_bindings (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id),
    target_key TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version >= 1),
    state TEXT NOT NULL CHECK (state IN ('live', 'cleared')),
    body TEXT NOT NULL CHECK (json_valid(body))
);

CREATE UNIQUE INDEX terminal_bindings_live_target
    ON terminal_bindings(target_key) WHERE state = 'live';

CREATE INDEX terminal_bindings_by_project ON terminal_bindings(project_id, id);
