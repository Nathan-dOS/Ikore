-- The first writing claim pins both branch and object, including unborn branches.
CREATE TABLE checkout_bases (
  project TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  execution TEXT NOT NULL,
  branch TEXT NOT NULL,
  oid TEXT NOT NULL,
  changed INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY(project,execution)
);
CREATE INDEX history_by_file ON write_history(project,path COLLATE NOCASE,seq);
CREATE TRIGGER retire_checkout_base AFTER UPDATE OF status ON pulsations
WHEN NEW.status IN ('done','failed') AND OLD.status != NEW.status BEGIN
    DELETE FROM checkout_bases WHERE project=NEW.project_id AND execution=NEW.id;
END;
