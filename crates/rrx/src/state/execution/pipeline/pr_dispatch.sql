CREATE TABLE pipeline_pr_dispatches (
 goal_id TEXT PRIMARY KEY NOT NULL REFERENCES pipeline_pr_intents(goal_id),
 project_id TEXT NOT NULL,
 repository_id TEXT NOT NULL CHECK(length(repository_id) BETWEEN 1 AND 256),
 attempt_id TEXT UNIQUE NOT NULL CHECK(length(attempt_id)=36),
 owner_epoch INTEGER NOT NULL CHECK(owner_epoch>0),
 FOREIGN KEY(goal_id,project_id) REFERENCES goals(id,project_id)
) STRICT;

CREATE TRIGGER pipeline_pr_dispatches_insert BEFORE INSERT ON pipeline_pr_dispatches WHEN
 NEW.owner_epoch IS NOT (SELECT epoch FROM runtime_epoch WHERE singleton=1) OR
 NOT EXISTS(SELECT 1 FROM pipeline_pr_intents WHERE goal_id=NEW.goal_id AND project_id=NEW.project_id) OR
 EXISTS(SELECT 1 FROM pipeline_pr_dispatches
        WHERE goal_id=NEW.goal_id OR attempt_id=NEW.attempt_id OR rowid=NEW.rowid)
BEGIN SELECT RAISE(ABORT,'PR dispatch requires current owner and an unused intent'); END;

CREATE TRIGGER pipeline_pr_dispatches_rowid AFTER INSERT ON pipeline_pr_dispatches WHEN NEW.rowid<=0
BEGIN SELECT RAISE(ABORT,'PR dispatch rowid must be positive'); END;

CREATE TRIGGER pipeline_pr_dispatches_no_update BEFORE UPDATE ON pipeline_pr_dispatches
BEGIN SELECT RAISE(ABORT,'PR dispatch is immutable'); END;

CREATE TRIGGER pipeline_pr_dispatches_no_delete BEFORE DELETE ON pipeline_pr_dispatches
BEGIN SELECT RAISE(ABORT,'PR dispatch is retained'); END;
