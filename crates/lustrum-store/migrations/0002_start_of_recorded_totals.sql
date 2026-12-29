-- When the period that the total covers began. NULL when that isn't known.
ALTER TABLE recorded_total ADD COLUMN starts_at INTEGER;
