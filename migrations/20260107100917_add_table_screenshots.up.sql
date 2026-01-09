-- Add up migration script here
-- Create screenshots table
CREATE TABLE IF NOT EXISTS screenshots (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    timestamp INTEGER NOT NULL,
    filepath TEXT NOT NULL,
    window_name TEXT,
    process_name TEXT,
    created_at TEXT NOT NULL,
    UNIQUE(filepath)
);

-- Create index for faster queries
CREATE INDEX IF NOT EXISTS idx_timestamp ON screenshots(timestamp DESC);
CREATE INDEX IF NOT EXISTS idx_window_name ON screenshots(window_name);
