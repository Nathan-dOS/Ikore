-- One transactional release point. A checkpoint, interruption or restart
-- never ends an execution. Explicit revocation is still permanent.
CREATE VIEW finish_execution_writes AS
  SELECT project,execution FROM checkout_bases WHERE 0;

CREATE TRIGGER release_execution_resources INSTEAD OF INSERT ON finish_execution_writes BEGIN
  DELETE FROM write_owners WHERE project=NEW.project AND execution=NEW.execution;
  DELETE FROM write_waiters WHERE project=NEW.project AND execution=NEW.execution;
  DELETE FROM write_commands WHERE project=NEW.project AND execution=NEW.execution;
  DELETE FROM checkout_bases WHERE project=NEW.project AND execution=NEW.execution;
END;

DROP TRIGGER end_pulsation_writes;
DROP TRIGGER retire_checkout_base;

CREATE TRIGGER end_pulsation_writes AFTER UPDATE OF status ON pulsations
WHEN NEW.status IN ('done','failed') AND OLD.status<>NEW.status BEGIN
  INSERT INTO finish_execution_writes VALUES(NEW.project_id,NEW.id);
END;

CREATE TRIGGER end_pipeline_writes AFTER UPDATE OF status ON custom_pipeline_runs
WHEN NEW.status IN ('done','failed','cancelled') AND OLD.status<>NEW.status BEGIN
  INSERT INTO finish_execution_writes VALUES(NEW.project_id,NEW.id);
END;

CREATE TRIGGER end_background_writes AFTER UPDATE OF status ON jobs
WHEN NEW.job_class='background' AND NEW.status IN ('done','failed') AND OLD.status<>NEW.status BEGIN
  INSERT INTO finish_execution_writes VALUES(
    COALESCE(NEW.project_id,(SELECT project_id FROM pulsations WHERE id=NEW.pulsation_id)),NEW.id);
END;

CREATE TRIGGER end_verifier_writes AFTER UPDATE OF status ON stage_verifier_runs
WHEN NEW.status NOT IN ('pending','running') AND OLD.status<>NEW.status BEGIN
  INSERT INTO finish_execution_writes SELECT project_id,NEW.id FROM pulsations WHERE id=NEW.pulsation_id;
END;

-- Repair only reservations whose durable execution is known to have ended.
INSERT INTO finish_execution_writes
  SELECT project,execution FROM (
    SELECT project,execution FROM checkout_bases UNION SELECT project,execution FROM write_owners
    UNION SELECT project,execution FROM write_waiters UNION SELECT project,execution FROM write_commands
  ) w
  WHERE EXISTS(SELECT 1 FROM pulsations p WHERE p.id=w.execution AND p.project_id=w.project AND p.status IN ('done','failed'))
     OR EXISTS(SELECT 1 FROM custom_pipeline_runs r WHERE r.id=w.execution AND r.project_id=w.project AND r.status IN ('done','failed','cancelled'))
     OR EXISTS(SELECT 1 FROM jobs j WHERE j.id=w.execution AND j.job_class='background' AND j.status IN ('done','failed'))
     OR EXISTS(SELECT 1 FROM stage_verifier_runs v WHERE v.id=w.execution AND v.status NOT IN ('pending','running'));
