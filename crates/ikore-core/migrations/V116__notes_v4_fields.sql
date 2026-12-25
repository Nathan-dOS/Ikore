-- Feature 28 4D6 (ADR-029 amendment, N244/N245): what the Notes v4 screen adds to a note.
-- Strictly additive: every existing row keeps its words and reads as seen, unpinned and not
-- archived. The Scribe's contract and V50 stay as they are.

-- A note is new until the developer opens or keeps it; pinned and archived are mutually
-- exclusive, which the host keeps.
ALTER TABLE companion_notes ADD COLUMN is_new INTEGER NOT NULL DEFAULT 0
  CHECK (is_new IN (0, 1));
ALTER TABLE companion_notes ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0
  CHECK (pinned IN (0, 1));
ALTER TABLE companion_notes ADD COLUMN archived INTEGER NOT NULL DEFAULT 0
  CHECK (archived IN (0, 1));

-- The version an adjustment replaced, kept on the turn that replaced it, and when the developer
-- undid it. Undo reaches only the last adjustment (R120).
ALTER TABLE companion_note_turns ADD COLUMN previous_json TEXT
  CHECK (previous_json IS NULL OR json_valid(previous_json));
ALTER TABLE companion_note_turns ADD COLUMN undone_at TEXT;

-- The wall reads the newest notes of every project.
CREATE INDEX idx_companion_notes_created ON companion_notes(created_at DESC, id DESC);
