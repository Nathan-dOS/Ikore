-- Feature 28, 3F cut 4. The creation owns its frozen architecture view and
-- the exact assessments the developer reviewed. All V112 receipts remain valid.
-- Raw projects cannot retain a graph, even while their creation is active.
CREATE TABLE forge_creation_architecture (
    creation_id TEXT PRIMARY KEY REFERENCES forge_creations(id) ON DELETE CASCADE,
    base TEXT NOT NULL CHECK(base IN ('A','B','C')),
    context_json TEXT NOT NULL CHECK(json_valid(context_json) AND json_extract(context_json,'$.base')=base),
    graph_json TEXT CHECK(graph_json IS NULL OR json_valid(graph_json)),
    CHECK (base <> 'C' OR (graph_json IS NULL AND json_array_length(context_json,'$.parts')=0
        AND json_array_length(context_json,'$.stars')=0 AND json_array_length(context_json,'$.rules')=0))
);
CREATE TABLE forge_creation_fits (
    creation_id TEXT NOT NULL REFERENCES forge_creations(id) ON DELETE CASCADE,
    plan_version INTEGER NOT NULL CHECK(plan_version>0),
    fits_json TEXT NOT NULL CHECK(json_valid(fits_json)),
    PRIMARY KEY (creation_id,plan_version)
);
CREATE TABLE forge_architecture_choices (
    project_id TEXT PRIMARY KEY REFERENCES projects(id) ON DELETE CASCADE,
    creation_id TEXT NOT NULL,
    answer TEXT CHECK(answer IN ('load','continue'))
);
CREATE TABLE forge_architecture_cards (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    feature_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('save_patterns','review_plan','full_analysis')),
    subject TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'open' CHECK(state IN ('pending_delivery','open','answered')),
    PRIMARY KEY (project_id,feature_id,kind,subject)
);
CREATE TABLE forge_ruptures (
    creation_id TEXT NOT NULL REFERENCES forge_creations(id) ON DELETE CASCADE,
    assessment_version INTEGER NOT NULL,
    rule_id TEXT NOT NULL,
    analysis_json TEXT NOT NULL CHECK(json_valid(analysis_json)),
    state TEXT NOT NULL CHECK(state IN ('open','planning','comparing','review','decided','not_conflict','adjusted')),
    reason TEXT,
    decision_json TEXT CHECK(decision_json IS NULL OR json_valid(decision_json)),
    PRIMARY KEY(creation_id,assessment_version,rule_id)
);
CREATE TABLE forge_rupture_jobs (
    creation_id TEXT PRIMARY KEY REFERENCES forge_creations(id) ON DELETE CASCADE,
    assessment_version INTEGER NOT NULL,
    rule_id TEXT NOT NULL,
    FOREIGN KEY(creation_id,assessment_version,rule_id)
        REFERENCES forge_ruptures(creation_id,assessment_version,rule_id)
);
CREATE TABLE forge_rupture_publications (
    creation_id TEXT NOT NULL,
    assessment_version INTEGER NOT NULL,
    rule_id TEXT NOT NULL,
    intent_json TEXT NOT NULL CHECK(json_valid(intent_json)),
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','published')),
    PRIMARY KEY(creation_id,assessment_version,rule_id),
    FOREIGN KEY(creation_id,assessment_version,rule_id)
        REFERENCES forge_ruptures(creation_id,assessment_version,rule_id) ON DELETE CASCADE
);
CREATE TABLE forge_approved_fits (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    feature_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    task_id TEXT NOT NULL,
    fit_json TEXT NOT NULL CHECK(json_valid(fit_json)),
    decision_json TEXT NOT NULL CHECK(json_valid(decision_json)),
    PRIMARY KEY(project_id,feature_id,revision,task_id)
);
CREATE INDEX forge_approved_fits_dispatch ON forge_approved_fits(project_id,task_id,revision);
CREATE TABLE forge_rupture_runs (
    run_id TEXT PRIMARY KEY,
    creation_id TEXT NOT NULL REFERENCES forge_creations(id) ON DELETE CASCADE
);
CREATE TABLE forge_stronger_suggestions (
    creation_id TEXT PRIMARY KEY REFERENCES forge_creations(id) ON DELETE CASCADE,
    model TEXT NOT NULL,
    seen INTEGER NOT NULL DEFAULT 0 CHECK(seen IN (0,1))
);

-- A retry, a resumed turn and an additional round all belong to the
-- same analysis. A comparison can never become the latest main assessment.
CREATE TRIGGER forge_capture_rupture_run AFTER INSERT ON pipeline_node_runs
WHEN NEW.agent_id IN ('compass','sextant')
BEGIN
    INSERT OR IGNORE INTO forge_rupture_runs(run_id,creation_id)
        SELECT NEW.id,c.id FROM forge_creations c
        JOIN forge_rupture_jobs j ON j.creation_id=c.id
        WHERE c.execution_id=NEW.execution_id;
END;

-- A human can ask to review a plan against changed rules. Historical plan
-- versions keep their original base. C never has persisted observations.
CREATE TABLE forge_prior_architecture (
    creation_id TEXT NOT NULL REFERENCES forge_creations(id) ON DELETE CASCADE,
    plan_version INTEGER NOT NULL CHECK(plan_version>0),
    context_json TEXT NOT NULL CHECK(json_valid(context_json)),
    PRIMARY KEY(creation_id,plan_version)
);
CREATE TABLE forge_dispatched_fits (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    pulsation_id TEXT PRIMARY KEY,
    base TEXT NOT NULL CHECK(base IN ('A','B','C'))
);
