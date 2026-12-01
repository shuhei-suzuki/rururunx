-- Every fixed-size or checked column first, then every variable-length text
-- column, so reading `version` or `state` never walks the overflow pages of
-- a text value. `id` stays the primary key. A text `version` would compare
-- above 1, so its CHECK also requires an integer.
CREATE TABLE terminal_bindings (
    version INTEGER NOT NULL CHECK (typeof(version) = 'integer' AND version >= 1),
    state TEXT NOT NULL CHECK (state IN ('live', 'cleared')),
    id TEXT PRIMARY KEY NOT NULL,
    project_id TEXT NOT NULL REFERENCES projects(id),
    target_key TEXT NOT NULL,
    body TEXT NOT NULL CHECK (json_valid(body))
);

CREATE UNIQUE INDEX terminal_bindings_live_target
    ON terminal_bindings(target_key) WHERE state = 'live';

CREATE INDEX terminal_bindings_by_project ON terminal_bindings(project_id, id);
