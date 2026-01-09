use anyhow::Result;
use chrono::Local;
use sqlx::{migrate::MigrateDatabase, sqlite::SqlitePool, Row};
use std::path::PathBuf;

use crate::ScreenshotData;

// Database management with SQLx
pub struct Database {
    pool: SqlitePool,
}

impl Database {
    /*    pub async fn new(path: &PathBuf) -> Result<Self> {
            std::fs::create_dir_all(path)?;

            let db_path = path.join("screenshots.db");

            // Convert to absolute path - this fixes the issue!
            let absolute_db_path = db_path.canonicalize().unwrap_or_else(|_| {
                // If file doesn't exist yet, canonicalize the parent and add filename
                let parent = path.canonicalize().expect("Parent dir must exist");
                parent.join("screenshots.db")
            });

            let db_url = format!("sqlite://{}", absolute_db_path.display());
            println!("Database URL: {}", db_url);

            // Create connection pool
            let pool = SqlitePool::connect(&db_url).await?;

            // Run migrations
            sqlx::migrate!("./migrations").run(&pool).await?;

            Ok(Database { pool })
        }
    */
    pub async fn new(path: &PathBuf) -> Result<Self> {
        let db_path = path.join("screenshots.db");
        let db_url = format!("sqlite://{}", db_path.display());

        // Create database file
        if !sqlx::Sqlite::database_exists(&db_url).await? {
            sqlx::Sqlite::create_database(&db_url).await?;
        }

        // Create connection pool
        let pool = SqlitePool::connect(&db_url).await?;

        // Run migrations
        sqlx::migrate!("./migrations").run(&pool).await?;

        Ok(Database { pool })
    }
    pub async fn insert_screenshot(
        &self,
        timestamp: i64,
        filepath: &str,
        window_name: &str,
        process_name: &str,
    ) -> Result<i64> {
        let created_at = Local::now().to_rfc3339();

        let result = sqlx::query(
            "INSERT INTO screenshots (timestamp, filepath, window_name, process_name, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
        )
        .bind(timestamp)
        .bind(filepath)
        .bind(window_name)
        .bind(process_name)
        .bind(created_at)
        .execute(&self.pool)
        .await?;

        Ok(result.last_insert_rowid())
    }

    pub async fn get_recent_screenshots(&self, limit: i64) -> Result<Vec<ScreenshotData>> {
        let rows = sqlx::query(
            "SELECT id, timestamp, filepath, window_name, created_at 
             FROM screenshots 
             ORDER BY timestamp DESC 
             LIMIT ?1",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;

        let screenshots = rows
            .iter()
            .map(|row| ScreenshotData {
                id: row.get::<i64, _>("id") as i32,
                timestamp: row.get::<String, _>("created_at").into(),
                window_name: row
                    .get::<Option<String>, _>("window_name")
                    .unwrap_or_else(|| "Unknown".to_string())
                    .into(),
                filepath: row.get::<String, _>("filepath").into(),
            })
            .collect();

        Ok(screenshots)
    }

    pub async fn delete_screenshot(&self, id: i64) -> Result<()> {
        sqlx::query("DELETE FROM screenshots WHERE id = ?1")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn count_screenshots(&self) -> Result<i64> {
        let row = sqlx::query("SELECT COUNT(*) as count FROM screenshots")
            .fetch_one(&self.pool)
            .await?;

        Ok(row.get::<i64, _>("count"))
    }

    pub async fn get_screenshot_path(&self, id: i64) -> Result<String> {
        let row = sqlx::query("SELECT filepath FROM screenshots WHERE id = ?1")
            .bind(id)
            .fetch_one(&self.pool)
            .await?;

        Ok(row.get::<String, _>("filepath"))
    }
}
