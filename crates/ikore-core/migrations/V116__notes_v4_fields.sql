-- Feature 28 4D6 (ADR-029 amendment, N244/N245): what the Notes v4 screen adds to a note.
-- Strictly additive, in tables of its own: no existing table changes shape. A note without a row
-- here reads as seen, unpinned and not archived, which is what every note before V116 is.

-- A note is new until the developer opens or keeps it; pinned and archived are mutually
-- exclusive, which the host keeps.
CREATE TABLE companion_note_marks (
  note_id TEXT PRIMARY KEY REFERENCES companion_notes(id) ON DELETE CASCADE,
  is_new INTEGER NOT NULL DEFAULT 0 CHECK (is_new IN (0, 1)),
  pinned INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1)),
  archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1))
);

-- The version a refinement replaced, kept beside the turn that replaced it, and when the
-- developer undid it. Undo reaches only the last refinement (R120).
CREATE TABLE companion_note_versions (
  turn_id TEXT PRIMARY KEY REFERENCES companion_note_turns(id) ON DELETE CASCADE,
  previous_json TEXT NOT NULL CHECK (json_valid(previous_json)),
  undone_at TEXT
);

-- The wall reads the newest notes of every project.
CREATE INDEX idx_companion_notes_created ON companion_notes(created_at DESC, id DESC);
