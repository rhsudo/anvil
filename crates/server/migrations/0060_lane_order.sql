-- The first copy of the lanes (0059) numbered them in the order it met the issues. Nothing could move a lane since, so
-- each repository's are numbered again: by their leading number (2 before 10), then by name.
UPDATE lanes SET position = r.n FROM (
    SELECT id, ROW_NUMBER() OVER (
        PARTITION BY path ORDER BY name GLOB '[0-9]*' DESC, CAST(name AS INTEGER), name COLLATE NOCASE
    ) - 1 AS n FROM lanes
) AS r WHERE r.id = lanes.id;
