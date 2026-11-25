CREATE TABLE pipeline_issue_dispatches (
 request_id TEXT PRIMARY KEY NOT NULL CHECK(length(request_id)=36),
 project_id TEXT NOT NULL REFERENCES projects(id),
 repository_id TEXT NOT NULL CHECK(length(repository_id) BETWEEN 1 AND 256),
 request_sha256 TEXT NOT NULL CHECK(length(request_sha256)=64 AND request_sha256 NOT GLOB '*[^0-9a-f]*'),
 ingress_uid INTEGER NOT NULL CHECK(ingress_uid>=0),
 accepted_epoch INTEGER NOT NULL CHECK(accepted_epoch>0),
 issue_number INTEGER,
 observed_epoch INTEGER,
 UNIQUE(repository_id,issue_number),
 CHECK((issue_number IS NULL AND observed_epoch IS NULL) OR
       (issue_number IS NOT NULL AND issue_number>0 AND observed_epoch IS NOT NULL AND observed_epoch>=accepted_epoch))
) STRICT;

CREATE TRIGGER pipeline_issue_dispatches_insert BEFORE INSERT ON pipeline_issue_dispatches WHEN
 NEW.accepted_epoch IS NOT (SELECT epoch FROM runtime_epoch WHERE singleton=1) OR
 NEW.issue_number IS NOT NULL OR NEW.observed_epoch IS NOT NULL OR
 EXISTS(SELECT 1 FROM pipeline_issue_dispatches WHERE request_id=NEW.request_id OR rowid=NEW.rowid)
BEGIN SELECT RAISE(ABORT,'Issue dispatch requires current owner and a new request'); END;

CREATE TRIGGER pipeline_issue_dispatches_rowid AFTER INSERT ON pipeline_issue_dispatches WHEN NEW.rowid<=0
BEGIN SELECT RAISE(ABORT,'Issue dispatch rowid must be positive'); END;

CREATE TRIGGER pipeline_issue_dispatches_observe BEFORE UPDATE ON pipeline_issue_dispatches WHEN
 OLD.rowid IS NOT NEW.rowid OR OLD.request_id IS NOT NEW.request_id OR
 OLD.project_id IS NOT NEW.project_id OR OLD.repository_id IS NOT NEW.repository_id OR
 OLD.request_sha256 IS NOT NEW.request_sha256 OR OLD.ingress_uid IS NOT NEW.ingress_uid OR
 OLD.accepted_epoch IS NOT NEW.accepted_epoch OR OLD.issue_number IS NOT NULL OR
 NEW.issue_number IS NULL OR NEW.observed_epoch IS NOT (SELECT epoch FROM runtime_epoch WHERE singleton=1) OR
 EXISTS(SELECT 1 FROM pipeline_issue_dispatches WHERE repository_id=NEW.repository_id AND issue_number=NEW.issue_number)
BEGIN SELECT RAISE(ABORT,'Issue receipt requires one matching unresolved dispatch'); END;

CREATE TRIGGER pipeline_issue_dispatches_no_delete BEFORE DELETE ON pipeline_issue_dispatches
BEGIN SELECT RAISE(ABORT,'Issue dispatch is retained'); END;
