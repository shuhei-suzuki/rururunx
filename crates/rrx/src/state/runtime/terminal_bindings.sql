-- Fixed-size and checked columns first, the long `target_key` and `body` last,
-- so reading an earlier column never walks their overflow pages.
CREATE TABLE terminal_bindings (
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id),
    version INTEGER NOT NULL CHECK (version >= 1),
    state TEXT NOT NULL CHECK (state IN ('live', 'cleared')),
    target_key TEXT NOT NULL,
    body TEXT NOT NULL CHECK (json_valid(body))
);

CREATE UNIQUE INDEX terminal_bindings_live_target
    ON terminal_bindings(target_key) WHERE state = 'live';

CREATE INDEX terminal_bindings_by_project ON terminal_bindings(project_id, id);
