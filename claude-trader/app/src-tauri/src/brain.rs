//! Settings > Data folder: export the brain to one file and import it on another computer. The logic is in `engine::brain` and tested there.
//! An import closes the open paper positions the normal way, stops the engine, imports, and starts the engine again.

use crate::{start_engine, AppPaths, EngineCtl};
use engine::brain::{self, ExportOpts, ImportReport, Mode, Summary};
use engine::datadir;
use engine::hub::Hub;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BrainCheck {
    summary: Summary,
    open_positions: u32,
}

fn ready(paths: &AppPaths) -> Result<(), String> {
    if paths.first_run() {
        return Err("Choose where to keep the data first.".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn brain_export(dest: String, opts: ExportOpts, app: tauri::AppHandle, paths: tauri::State<'_, AppPaths>) -> Result<Summary, String> {
    ready(&paths)?;
    let (db_path, pm, version) = (paths.db.clone(), paths.layout.pattern_memory(), app.package_info().version.to_string());
    tauri::async_runtime::spawn_blocking(move || {
        let db = engine::db::Db::open(&db_path)?;
        let mut dest = PathBuf::from(dest);
        if dest.extension().and_then(|x| x.to_str()) != Some(brain::EXTENSION) {
            dest.set_extension(brain::EXTENSION);
        }
        let vault = brain::connected_vault(&db);
        brain::export(&db, &pm, vault.as_deref(), &dest, opts, engine::rpc::now_ms(), &version)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// What a file holds, before anything is changed.
#[tauri::command]
pub async fn brain_check(path: String, hub: tauri::State<'_, Arc<Hub>>) -> Result<BrainCheck, String> {
    let open_positions = hub.command("open-count").parse().unwrap_or(0);
    let summary = tauri::async_runtime::spawn_blocking(move || brain::inspect(&PathBuf::from(path))).await.map_err(|e| e.to_string())??;
    Ok(BrainCheck { summary, open_positions })
}

#[tauri::command]
pub async fn brain_import(path: String, mode: Mode, app: tauri::AppHandle, paths: tauri::State<'_, AppPaths>, hub: tauri::State<'_, Arc<Hub>>, ctl: tauri::State<'_, EngineCtl>) -> Result<ImportReport, String> {
    ready(&paths)?;
    let file = PathBuf::from(path);
    // 1. refuse a bad file before anything is stopped
    let f = file.clone();
    tauri::async_runtime::spawn_blocking(move || brain::inspect(&f)).await.map_err(|e| e.to_string())??;
    // 2. new entries stop and open paper positions are sold through the normal exit path
    hub.command("update-close");
    let mut open = hub.command("open-count").parse::<u32>().unwrap_or(0);
    for _ in 0..120 {
        if open == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        open = hub.command("open-count").parse().unwrap_or(0);
    }
    if open > 0 {
        hub.command("update-close-cancel");
        return Err(format!("{open} paper position{} could not be closed yet, so nothing was imported. Try again in a minute.", if open == 1 { "" } else { "s" }));
    }
    // 3. stop the engine so nothing it holds in memory overwrites what is imported, import, start it again
    hub.log("brain: engine stopped for an import".to_string());
    ctl.stop_and_wait().await;
    let (db_path, root) = (paths.db.clone(), datadir::DataLayout::new(paths.layout.root()).root().to_path_buf());
    let res = tauri::async_runtime::spawn_blocking(move || {
        let db = engine::db::Db::open(&db_path)?;
        let vault = brain::import_vault_dir(&db, &root);
        brain::import(&db, &root, &vault, &file, mode, engine::rpc::now_ms())
    })
    .await
    .map_err(|e| e.to_string());
    start_engine(&app)?;
    let res = res?;
    match &res {
        Ok(r) => hub.log(format!("brain: import finished ({} kinds of records added, backup at {})", r.added.len(), r.backup)),
        Err(e) => hub.log(format!("brain: import failed, the database was not changed: {e}")),
    }
    res
}
