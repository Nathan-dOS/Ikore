-- What a Companion conversation is about, what each reply cites and what nobody has read yet
-- (Feature 28, 4E). Presentation facts only: nothing here grants or records a decision.
CREATE TABLE companion_attachments (
  conversation_id TEXT NOT NULL REFERENCES chat_conversations(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK(kind IN ('run', 'agent', 'checkpoint', 'question', 'alert')),
  -- The execution, agent or checkpoint the attachment is about.
  subject_id TEXT NOT NULL,
  -- The project the subject lives in, which need not be the conversation's. It is not called
  -- project_id: deleting a project refuses to reach rows that column gives to another one.
  source_project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  label TEXT NOT NULL CHECK(length(label) BETWEEN 1 AND 200),
  -- The "needs you" entry whose buttons the conversation shows as shortcuts (I49).
  need_id TEXT,
  attached_at TEXT NOT NULL,
  -- When the developer answered that entry, so its shortcut says so everywhere (N129).
  resolved_at TEXT,
  PRIMARY KEY(conversation_id, kind, subject_id)
);
-- The link from an execution's history to the conversations about it (N134).
CREATE INDEX companion_attachments_subject ON companion_attachments(kind, subject_id);

CREATE TABLE companion_reply_evidence (
  message_id TEXT NOT NULL REFERENCES chat_messages(id) ON DELETE CASCADE,
  ordinal INTEGER NOT NULL CHECK(ordinal >= 0),
  kind TEXT NOT NULL CHECK(kind IN ('logs', 'pulsation', 'file', 'pipeline')),
  -- Where it was read. It goes when that project is deleted.
  source_project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
  subject_id TEXT NOT NULL,
  label TEXT NOT NULL CHECK(length(label) BETWEEN 1 AND 200),
  occurred_at TEXT,
  PRIMARY KEY(message_id, ordinal)
);

-- A reply that arrived while nobody was looking at its conversation.
CREATE TABLE companion_unread (
  conversation_id TEXT PRIMARY KEY REFERENCES chat_conversations(id) ON DELETE CASCADE,
  since TEXT NOT NULL
);
