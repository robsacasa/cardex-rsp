use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter};
use xxhash_rust::xxh64::Xxh64;

#[derive(Debug, Serialize, Clone)]
pub struct ScanResult {
    pub raw_count: usize,
    pub jpg_count: usize,
    pub photo_count: usize,
    pub video_count: usize,
    pub total_files: usize,
    pub total_bytes: u64,
    pub already_ingested: usize,
    pub new_files: usize,
    pub safe_to_format: bool,
}

#[derive(Debug, Deserialize)]
pub struct IngestRequest {
    pub source_path: String,
    pub client: String,
    pub event: String,
    #[serde(default)]
    pub year: Option<u64>,
    pub photos_dest: String,
    pub videos_dest: String,
    pub workflow: String,
    pub include_jpg: bool,
    #[serde(default)]
    pub backup_enabled: bool,
    #[serde(default)]
    pub backup_photos_dest: String,
    #[serde(default)]
    pub backup_videos_dest: String,
}

#[derive(Debug, Serialize, Clone)]
pub struct IngestProgress {
    pub current_file: String,
    pub processed_files: usize,
    pub total_files: usize,
    pub processed_bytes: u64,
    pub total_bytes: u64,
    pub speed_mbps: f64,
    pub status: String,
}

#[derive(Debug, Serialize, Clone)]
pub struct IngestSummary {
    pub total_files: usize,
    pub total_bytes: u64,
    pub verified_ok: usize,
    pub errors: Vec<String>,
    pub report_path: String,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct HistoryDb {
    ingested_hashes: HashSet<String>,
}

fn history_file_path() -> PathBuf {
    let base = std::env::var("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("."));
    base.join("CardexRSP").join("cardex_history.json")
}

fn load_history() -> HistoryDb {
    let path = history_file_path();
    if let Ok(content) = fs::read_to_string(&path) {
        if let Ok(db) = serde_json::from_str::<HistoryDb>(&content) {
            return db;
        }
    }
    HistoryDb::default()
}

fn save_history(db: &HistoryDb) {
    let path = history_file_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(db) {
        let _ = fs::write(&path, json);
    }
}

fn current_year() -> u64 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    1970 + (secs / 31_556_952)
}

fn sanitize_segment(text: &str) -> String {
    text.trim()
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
        .filter(|c| !c.is_whitespace())
        .collect()
}

fn build_file_name(
    year: u64,
    client_or_event: &str,
    session_name: &str,
    sequence_number: usize,
    extension: &str,
) -> String {
    let clean_client = {
        let s = sanitize_segment(client_or_event);
        if s.is_empty() {
            "Cliente".to_string()
        } else {
            s
        }
    };
    let clean_session = {
        let s = sanitize_segment(session_name);
        if s.is_empty() {
            "Sesion".to_string()
        } else {
            s
        }
    };
    let seq = format!("{:04}", sequence_number);
    let clean_ext = extension.trim_start_matches('.').to_lowercase();

    format!(
        "{} - {} - {} - {}.{}",
        year, clean_client, clean_session, seq, clean_ext
    )
}

fn is_raw_extension(ext: &str) -> bool {
    matches!(
        ext.to_lowercase().as_str(),
        "arw" | "cr2" | "cr3" | "nef" | "nrw" | "raf" | "dng" | "orf" | "rw2" | "pef" | "srw"
    )
}

fn is_jpg_extension(ext: &str) -> bool {
    matches!(
        ext.to_lowercase().as_str(),
        "jpg" | "jpeg" | "heif" | "heic"
    )
}

fn is_video_extension(ext: &str) -> bool {
    matches!(
        ext.to_lowercase().as_str(),
        "mp4" | "mov" | "mxf" | "braw" | "r3d" | "avi" | "mkv" | "mts"
    )
}

#[derive(Clone, Copy)]
enum MediaKind {
    Raw,
    Jpg,
    Video,
}

fn collect_files(dir: &Path, include_jpg: bool, files: &mut Vec<(PathBuf, MediaKind)>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_files(&path, include_jpg, files);
            } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                if is_raw_extension(ext) {
                    files.push((path, MediaKind::Raw));
                } else if include_jpg && is_jpg_extension(ext) {
                    files.push((path, MediaKind::Jpg));
                } else if is_video_extension(ext) {
                    files.push((path, MediaKind::Video));
                }
            }
        }
    }
}

fn hash_file_xxh64(path: &Path) -> Result<u64, std::io::Error> {
    let mut file = File::open(path)?;
    let mut hasher = Xxh64::new(0);
    let mut buffer = vec![0u8; 4 * 1024 * 1024];
    loop {
        let bytes_read = file.read(&mut buffer)?;
        if bytes_read == 0 {
            break;
        }
        hasher.update(&buffer[..bytes_read]);
    }
    Ok(hasher.digest())
}

fn copy_and_verify(src: &Path, dst: &Path) -> Result<(u64, u64), String> {
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let mut src_file = File::open(src).map_err(|e| e.to_string())?;
    let mut dst_file = File::create(dst).map_err(|e| e.to_string())?;
    let mut src_hasher = Xxh64::new(0);
    let mut buffer = vec![0u8; 4 * 1024 * 1024];
    let mut total_bytes: u64 = 0;

    loop {
        let n = src_file.read(&mut buffer).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        src_hasher.update(&buffer[..n]);
        dst_file
            .write_all(&buffer[..n])
            .map_err(|e| e.to_string())?;
        total_bytes += n as u64;
    }

    dst_file.sync_all().map_err(|e| e.to_string())?;
    let src_hash = src_hasher.digest();
    let dst_hash = hash_file_xxh64(dst).map_err(|e| e.to_string())?;

    if src_hash != dst_hash {
        return Err(format!(
            "Hash mismatch en {}: origen {:016x} != destino {:016x}",
            src.display(),
            src_hash,
            dst_hash
        ));
    }

    Ok((total_bytes, dst_hash))
}

#[tauri::command]
fn list_drives() -> Vec<String> {
    let mut drives = Vec::new();
    #[cfg(target_os = "windows")]
    {
        for letter in b'D'..=b'Z' {
            let path = format!("{}:\\", letter as char);
            if Path::new(&path).exists() {
                drives.push(path);
            }
        }
    }
    drives
}

#[tauri::command]
async fn scan_card(path: String, include_jpg: bool) -> Result<ScanResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = Path::new(&path);
        if !root.exists() {
            return Err(format!("La ruta no existe: {}", path));
        }

        let mut files = Vec::new();
        collect_files(root, include_jpg, &mut files);

        let mut raw_count = 0;
        let mut jpg_count = 0;
        let mut video_count = 0;
        let mut total_bytes = 0;

        for (file_path, kind) in &files {
            match kind {
                MediaKind::Raw => raw_count += 1,
                MediaKind::Jpg => jpg_count += 1,
                MediaKind::Video => video_count += 1,
            }
            if let Ok(meta) = fs::metadata(file_path) {
                total_bytes += meta.len();
            }
        }

        let photo_count = raw_count + jpg_count;
        let total_files = files.len();

        Ok(ScanResult {
            raw_count,
            jpg_count,
            photo_count,
            video_count,
            total_files,
            total_bytes,
            already_ingested: 0,
            new_files: total_files,
            safe_to_format: false,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn start_ingest(app: AppHandle, request: IngestRequest) -> Result<IngestSummary, String> {
    let source_root = PathBuf::from(&request.source_path);
    if !source_root.exists() {
        return Err(format!(
            "La ruta de origen no existe: {}",
            request.source_path
        ));
    }

    let mut files = Vec::new();
    collect_files(&source_root, request.include_jpg, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let total_files = files.len();
    let total_bytes: u64 = files
        .iter()
        .filter_map(|(p, _)| fs::metadata(p).ok().map(|m| m.len()))
        .sum();

    let year = request
        .year
        .filter(|&y| y > 1900)
        .unwrap_or_else(current_year);

    let backup_photos_root = request.backup_photos_dest.trim().to_string();
    let backup_videos_root = request.backup_videos_dest.trim().to_string();

    let mut history = load_history();
    let mut photo_seq: usize = 1;
    let mut video_seq: usize = 1;
    let mut processed_files = 0;
    let mut processed_bytes: u64 = 0;
    let mut verified_ok = 0;
    let mut errors: Vec<String> = Vec::new();
    let mut report_lines: Vec<String> = vec![
        "=== Cardex RSP - Reporte de Ingesta ===".to_string(),
        format!("Cliente: {}", request.client),
        format!("Evento: {}", request.event),
        format!("Año: {}", year),
        format!("Flujo: {}", request.workflow),
        format!("Origen: {}", request.source_path),
        format!(
            "Backup adicional: {}",
            if request.backup_enabled { "Sí" } else { "No" }
        ),
        format!("Total archivos: {}", total_files),
        "----------------------------------------".to_string(),
    ];

    let start_time = Instant::now();

    for (file_path, kind) in files {
        let is_photo = matches!(kind, MediaKind::Raw | MediaKind::Jpg);
        let original_name = file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("archivo");

        let ext = file_path.extension().and_then(|e| e.to_str()).unwrap_or("");

        let (dest_path, backup_path) = if request.workflow == "backup" {
            let rel = file_path.strip_prefix(&source_root).unwrap_or(&file_path);
            let primary = PathBuf::from(&request.photos_dest)
                .join(&request.client)
                .join(&request.event)
                .join(rel);

            let backup = if request.backup_enabled {
                if is_photo && !backup_photos_root.is_empty() {
                    Some(
                        PathBuf::from(&backup_photos_root)
                            .join(&request.client)
                            .join(&request.event)
                            .join(rel),
                    )
                } else if !is_photo && !backup_videos_root.is_empty() {
                    Some(
                        PathBuf::from(&backup_videos_root)
                            .join(&request.client)
                            .join(&request.event)
                            .join(rel),
                    )
                } else {
                    None
                }
            } else {
                None
            };

            (primary, backup)
        } else if is_photo {
            let new_name = build_file_name(year, &request.client, &request.event, photo_seq, ext);
            photo_seq += 1;
            let primary = PathBuf::from(&request.photos_dest)
                .join(&request.client)
                .join(&request.event)
                .join("Fotos")
                .join(&new_name);

            let backup = if request.backup_enabled && !backup_photos_root.is_empty() {
                Some(
                    PathBuf::from(&backup_photos_root)
                        .join(&request.client)
                        .join(&request.event)
                        .join("Fotos")
                        .join(&new_name),
                )
            } else {
                None
            };

            (primary, backup)
        } else {
            let new_name = build_file_name(year, &request.client, &request.event, video_seq, ext);
            video_seq += 1;
            let primary = PathBuf::from(&request.videos_dest)
                .join(&request.client)
                .join(&request.event)
                .join("Videos")
                .join(&new_name);

            let backup = if request.backup_enabled && !backup_videos_root.is_empty() {
                Some(
                    PathBuf::from(&backup_videos_root)
                        .join(&request.client)
                        .join(&request.event)
                        .join("Videos")
                        .join(&new_name),
                )
            } else {
                None
            };

            (primary, backup)
        };

        let _ = app.emit(
            "ingest-progress",
            IngestProgress {
                current_file: original_name.to_string(),
                processed_files,
                total_files,
                processed_bytes,
                total_bytes,
                speed_mbps: {
                    let elapsed = start_time.elapsed().as_secs_f64();
                    if elapsed > 0.0 {
                        (processed_bytes as f64 / (1024.0 * 1024.0)) / elapsed
                    } else {
                        0.0
                    }
                },
                status: "Copiando y verificando...".to_string(),
            },
        );

        match copy_and_verify(&file_path, &dest_path) {
            Ok((bytes, hash)) => {
                let hex = format!("{:016x}", hash);
                history.ingested_hashes.insert(hex.clone());
                verified_ok += 1;
                processed_bytes += bytes;
                report_lines.push(format!(
                    "[OK] {} -> {} (xxHash64: {})",
                    original_name,
                    dest_path.display(),
                    hex
                ));

                // Backup adicional opcional (si está activado y tiene ruta configurada)
                if let Some(b_path) = backup_path {
                    let _ = app.emit(
                        "ingest-progress",
                        IngestProgress {
                            current_file: original_name.to_string(),
                            processed_files,
                            total_files,
                            processed_bytes,
                            total_bytes,
                            speed_mbps: {
                                let elapsed = start_time.elapsed().as_secs_f64();
                                if elapsed > 0.0 {
                                    (processed_bytes as f64 / (1024.0 * 1024.0)) / elapsed
                                } else {
                                    0.0
                                }
                            },
                            status: "Creando backup y verificando...".to_string(),
                        },
                    );

                    match copy_and_verify(&dest_path, &b_path) {
                        Ok((_, b_hash)) => {
                            let b_hex = format!("{:016x}", b_hash);
                            report_lines.push(format!(
                                "[OK BACKUP] {} -> {} (xxHash64: {})",
                                original_name,
                                b_path.display(),
                                b_hex
                            ));
                        }
                        Err(b_err) => {
                            errors.push(format!("Backup error en {}: {}", original_name, b_err));
                            report_lines.push(format!(
                                "[ERROR BACKUP] {}: {}",
                                original_name, b_err
                            ));
                        }
                    }
                }
            }
            Err(err) => {
                errors.push(err.clone());
                report_lines.push(format!("[ERROR] {}: {}", original_name, err));
            }
        }

        processed_files += 1;
    }

    save_history(&history);

    let report_dir = PathBuf::from(&request.photos_dest)
        .join(&request.client)
        .join(&request.event);
    fs::create_dir_all(&report_dir).map_err(|e| e.to_string())?;
    let report_path = report_dir.join("reporte_ingesta.txt");
    fs::write(&report_path, report_lines.join("\n")).map_err(|e| e.to_string())?;

    let _ = app.emit(
        "ingest-progress",
        IngestProgress {
            current_file: String::new(),
            processed_files,
            total_files,
            processed_bytes,
            total_bytes,
            speed_mbps: 0.0,
            status: "Completado".to_string(),
        },
    );

    Ok(IngestSummary {
        total_files,
        total_bytes,
        verified_ok,
        errors,
        report_path: report_path.to_string_lossy().to_string(),
    })
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            if cfg!(debug_assertions) {
                app.handle().plugin(
                    tauri_plugin_log::Builder::default()
                        .level(log::LevelFilter::Info)
                        .build(),
                )?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_drives,
            scan_card,
            start_ingest
        ])
        .run(tauri::generate_context!())
        .expect("error while building tauri application");
}