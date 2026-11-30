ALTER TABLE completed_runs ADD COLUMN incarnation TEXT NOT NULL DEFAULT '';
UPDATE completed_runs SET incarnation = lower(hex(randomblob(16)));
