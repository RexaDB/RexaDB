-- Daily usage for the websearch function. Only counts are stored, never queries.
-- The all-zero user_id row is the shared budget for the whole day.
CREATE TABLE IF NOT EXISTS rexa_private.web_search_usage (
    day date NOT NULL,
    user_id uuid NOT NULL,
    used integer NOT NULL DEFAULT 0 CHECK (used >= 0),
    PRIMARY KEY (day, user_id)
);
REVOKE ALL ON rexa_private.web_search_usage FROM PUBLIC;
