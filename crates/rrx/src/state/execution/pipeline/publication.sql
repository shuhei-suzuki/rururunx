CREATE TABLE pipeline_pr_intents (
 goal_id TEXT PRIMARY KEY NOT NULL REFERENCES pipeline_goal_completions(goal_id),
 project_id TEXT NOT NULL,
 ingress_uid INTEGER NOT NULL CHECK(ingress_uid >= 0),
 accepted_epoch INTEGER NOT NULL CHECK(accepted_epoch > 0),
 body TEXT NOT NULL CHECK(length(CAST(body AS BLOB)) <= 4096 AND json_valid(body)
    AND json_extract(body,'$.source.goal') IS goal_id
    AND json_extract(body,'$.source.project') IS project_id
    AND json_extract(body,'$.accepted_epoch') IS accepted_epoch),
 FOREIGN KEY(goal_id,project_id) REFERENCES goals(id,project_id)
) STRICT;

CREATE TRIGGER pipeline_pr_intents_insert BEFORE INSERT ON pipeline_pr_intents WHEN
 NEW.accepted_epoch IS NOT (SELECT epoch FROM runtime_epoch WHERE singleton=1) OR
 EXISTS(SELECT 1 FROM pipeline_pr_intents WHERE goal_id=NEW.goal_id OR rowid=NEW.rowid)
BEGIN SELECT RAISE(ABORT,'PR intent requires current owner and a new Goal intent'); END;

CREATE TRIGGER pipeline_pr_intents_rowid AFTER INSERT ON pipeline_pr_intents WHEN NEW.rowid<=0
BEGIN SELECT RAISE(ABORT,'PR intent rowid must be positive'); END;

CREATE TRIGGER pipeline_pr_intents_no_update BEFORE UPDATE ON pipeline_pr_intents
BEGIN SELECT RAISE(ABORT,'PR intent is immutable'); END;

CREATE TRIGGER pipeline_pr_intents_no_delete BEFORE DELETE ON pipeline_pr_intents
BEGIN SELECT RAISE(ABORT,'PR intent is retained'); END;
