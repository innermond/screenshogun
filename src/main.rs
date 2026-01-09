use anyhow::Result;
use chrono::Local;
use screenshots::Screen;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time;

mod storage;
use storage::sqlite::Database;

slint::include_modules!();

// Configuration
#[derive(Debug, Clone)]
struct Config {
    capture_interval: u64,
    storage_path: PathBuf,
}

impl Config {
    fn new() -> Self {
        //let storage_path = dirs::home_dir()
        //    .unwrap_or_else(|| PathBuf::from("."))
        //    .join(".screenshot-tracker");
        let storage_path = PathBuf::from(r".screenshots");
        if !storage_path.exists() {
            if let Err(e) = fs::create_dir(&storage_path) {
                //TODO better error handling
                panic!("Failed to create storage directory: {e}");
            }
        }
        println!("storage at: {}", storage_path.display());

        Config {
            capture_interval: 300, // 5 minutes default
            storage_path,
        }
    }
}

enum Capturing {
    Count(i64),
    Message(String),
}

// Screenshot capture
fn capture_screenshot(config: &Config) -> Result<(PathBuf, String)> {
    let screens = Screen::all()?;
    let screen = screens
        .first()
        .ok_or_else(|| anyhow::anyhow!("No screens found"))?;

    let image = screen.capture()?;

    let timestamp = Local::now().timestamp();
    let filename = format!("screenshot_{}.png", timestamp);
    let filepath = config.storage_path.join(&filename);

    image.save_with_format(&filepath, screenshots::image::ImageFormat::Png)?;

    let window_name = get_active_window_name();

    Ok((filepath, window_name))
}

// Get active window name (Linux X11)
fn get_active_window_name() -> String {
    #[cfg(target_os = "linux")]
    {
        use std::process::Command;

        // Try xdotool first
        if let Ok(output) = Command::new("xdotool")
            .args(&["getactivewindow", "getwindowname"])
            .output()
        {
            if output.status.success() {
                if let Ok(name) = String::from_utf8(output.stdout) {
                    return name.trim().to_string();
                }
            }
        }

        // Fallback to wmctrl
        if let Ok(output) = Command::new("wmctrl").args(&["-l"]).output() {
            if output.status.success() {
                if let Ok(list) = String::from_utf8(output.stdout) {
                    if let Some(line) = list.lines().next() {
                        let parts: Vec<&str> = line.split_whitespace().collect();
                        if parts.len() > 4 {
                            return parts[4..].join(" ");
                        }
                    }
                }
            }
        }
    }

    String::from("Unknown")
}

// Open screenshot with system default viewer
async fn open_screenshot(db: &Database, id: i64) -> Result<()> {
    let filepath = db.get_screenshot_path(id).await?;

    #[cfg(target_os = "linux")]
    {
        use std::process::Command;
        Command::new("xdg-open").arg(&filepath).spawn()?;
    }

    #[cfg(target_os = "macos")]
    {
        use std::process::Command;
        Command::new("open").arg(&filepath).spawn()?;
    }

    #[cfg(target_os = "windows")]
    {
        use std::process::Command;
        Command::new("cmd")
            .args(&["/C", "start", "", &filepath])
            .spawn()?;
    }

    Ok(())
}

// Delete screenshot file and database entry
async fn delete_screenshot_with_file(db: &Database, id: i64) -> Result<()> {
    // Get filepath before deleting from database
    if let Ok(filepath) = db.get_screenshot_path(id).await {
        // Delete from database
        db.delete_screenshot(id).await?;

        // Delete file
        if let Err(e) = tokio::fs::remove_file(&filepath).await {
            eprintln!("Warning: Could not delete file {}: {}", filepath, e);
        }
    }

    Ok(())
}

fn main() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let main_fut = async {
        let config = Arc::new(Mutex::new(Config::new()));
        let db = Arc::new(Database::new(&config.lock().await.storage_path).await?);

        let ui = AppWindow::new()?;
        let ui_weak = ui.as_weak();

        // Initialize UI
        let initial_count = db.count_screenshots().await?;
        ui.set_screenshot_count(initial_count as i32);
        ui.set_capture_interval(300);

        // Load recent screenshots
        let screenshots = db.get_recent_screenshots(50).await?;
        let model = ModelRc::new(VecModel::from(screenshots));
        ui.set_screenshots(model);

        // Capture state
        let is_capturing = Arc::new(Mutex::new(false));

        // Start capture callback
        {
            let ui_weak = ui_weak.clone();
            let is_capturing = is_capturing.clone();
            let config = config.clone();
            let db = db.clone();

            ui.on_start_capture(move || {
                let is_capturing = is_capturing.clone();
                let ui_weak = ui_weak.clone();
                let config = config.clone();
                let db = db.clone();

                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_is_capturing(true);
                    ui.set_status_message("Capturing started...".into());
                }

                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Capturing>();

                // Receiving data from other spawn
                tokio::spawn(async move {
                    while let Some(capturing) = rx.recv().await {
                        let ui_weak = ui_weak.clone();
                        slint::invoke_from_event_loop(move || {
                            if let Some(ui) = ui_weak.upgrade() {
                                match capturing {
                                    Capturing::Count(n) => {
                                        ui.set_screenshot_count(n as i32);
                                    }
                                    Capturing::Message(txt) => {
                                        ui.set_status_message(txt.into());
                                    }
                                }
                            }
                        })
                        .unwrap();
                    }
                });

                // Transmitting capturing status
                tokio::spawn(async move {
                    let tx = tx.clone();
                    let mut capturing = is_capturing.lock().await;
                    *capturing = true;
                    drop(capturing); // Release lock

                    while *is_capturing.lock().await {
                        let interval = { config.lock().await.capture_interval };

                        // Capture screenshot
                        let config_guard = config.lock().await;
                        match capture_screenshot(&config_guard) {
                            Ok((filepath, window_name)) => {
                                drop(config_guard); // Release lock before async operation

                                let timestamp = Local::now().timestamp();
                                let filepath_str = filepath.to_string_lossy().to_string();

                                match db
                                    .insert_screenshot(
                                        timestamp,
                                        &filepath_str,
                                        &window_name,
                                        "unknown",
                                    )
                                    .await
                                {
                                    Ok(id) => {
                                        //if let Some(ui) = ui_weak.upgrade() {
                                        if let Ok(count) = db.count_screenshots().await {
                                            if tx.send(Capturing::Count(count)).is_err() {
                                                break;
                                            };
                                        }

                                        let msg = format!("Captured: {} (ID: {})", window_name, id);
                                        if tx.send(Capturing::Message(msg)).is_err() {
                                            break;
                                        }
                                        //    ui.set_status_message(msg.into());

                                        //    // Refresh list
                                        //    if let Ok(screenshots) = db.get_recent_screenshots(50).await
                                        //    {
                                        //        let model = ModelRc::new(VecModel::from(screenshots));
                                        //        ui.set_screenshots(model);
                                        //    }
                                        //}
                                    }
                                    Err(e) => {
                                        eprintln!("Database error: {}", e);
                                        //if let Some(ui) = ui_weak.upgrade() {
                                        //    ui.set_status_message(format!("DB Error: {}", e).into());
                                        //}
                                    }
                                }
                            }
                            Err(e) => {
                                eprintln!("Capture error: {}", e);
                                //if let Some(ui) = ui_weak.upgrade() {
                                //    ui.set_status_message(format!("Error: {}", e).into());
                                //}
                            }
                        }

                        time::sleep(Duration::from_secs(interval)).await;
                    }
                });
            });
        }

        // Stop capture callback
        {
            let ui_weak = ui_weak.clone();
            let is_capturing = is_capturing.clone();

            ui.on_stop_capture(move || {
                let is_capturing = is_capturing.clone();
                let ui_weak = ui_weak.clone();

                tokio::spawn(async move {
                    let mut capturing = is_capturing.lock().await;
                    *capturing = false;
                    ui_weak
                        .upgrade_in_event_loop(move |ui| {
                            ui.set_is_capturing(false);
                            ui.set_status_message("Capturing stopped.".into());
                        })
                        .ok();
                });
            });
        }

        // Refresh list callback
        {
            let ui_weak = ui_weak.clone();
            let db = db.clone();

            ui.on_refresh_list(move || {
                let db = db.clone();
                let ui_weak = ui_weak.clone();

                tokio::spawn(async move {
                    if let Ok(screenshots) = db.get_recent_screenshots(50).await {
                        if let Ok(count) = db.count_screenshots().await {
                            ui_weak
                                .upgrade_in_event_loop(move |ui| {
                                    let model = ModelRc::new(VecModel::from(screenshots));
                                    ui.set_screenshots(model);
                                    ui.set_screenshot_count(count as i32);
                                })
                                .ok();
                        }
                    }
                });
            });
        }

        // Open screenshot callback
        {
            let ui_weak = ui_weak.clone();
            let db = db.clone();

            ui.on_open_screenshot(move |id| {
                let db = db.clone();
                let ui_weak = ui_weak.clone();

                tokio::spawn(async move {
                    match open_screenshot(&db, id as i64).await {
                        Ok(_) => {
                            if let Some(ui) = ui_weak.upgrade() {
                                ui.set_status_message(
                                    format!("Opening screenshot ID: {}", id).into(),
                                );
                            }
                        }
                        Err(e) => {
                            eprintln!("Error opening screenshot: {}", e);
                            if let Some(ui) = ui_weak.upgrade() {
                                ui.set_status_message(format!("Error opening: {}", e).into());
                            }
                        }
                    }
                });
            });
        }

        // Delete screenshot callback
        {
            let ui_weak = ui_weak.clone();
            let db = db.clone();

            ui.on_delete_screenshot(move |id| {
                let db = db.clone();
                let ui_weak = ui_weak.clone();

                tokio::spawn(async move {
                    match delete_screenshot_with_file(&db, id as i64).await {
                        Ok(_) => {
                            // Refresh list
                            if let Ok(screenshots) = db.get_recent_screenshots(50).await {
                                if let Ok(count) = db.count_screenshots().await {
                                    ui_weak
                                        .upgrade_in_event_loop(move |ui| {
                                            let model = ModelRc::new(VecModel::from(screenshots));
                                            ui.set_screenshots(model);
                                            ui.set_screenshot_count(count as i32);
                                            ui.set_status_message(
                                                format!("Deleted screenshot ID: {}", id).into(),
                                            );
                                        })
                                        .ok();
                                };
                            }
                        }
                        Err(e) => {
                            eprintln!("Error deleting screenshot: {}", e);
                            if let Some(ui) = ui_weak.upgrade() {
                                ui.set_status_message(format!("Delete error: {}", e).into());
                            }
                        }
                    }
                });
            });
        }

        // Update interval callback
        {
            let config = config.clone();

            ui.on_update_interval(move |interval| {
                let config = config.clone();

                tokio::spawn(async move {
                    let mut cfg = config.lock().await;
                    cfg.capture_interval = interval.max(1) as u64;
                    println!(
                        "Updated capture interval to {} seconds",
                        cfg.capture_interval
                    );
                });
            });
        }

        ui.window().on_close_requested(|| {
            println!("close request");
            slint::quit_event_loop().unwrap();
            slint::CloseRequestResponse::HideWindow
        });

        //ui.run()?;
        ui.show()?;
        // When closing window this stil run
        tokio::task::block_in_place(|| {
            println!("event loop start");
            //    ui.show().unwrap();
            slint::run_event_loop_until_quit().unwrap();
            println!("event loop quit");
        });

        Ok(())
    };
    runtime.block_on(main_fut)
}
