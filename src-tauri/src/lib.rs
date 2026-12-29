use serde::{Deserialize, Serialize};
use chrono::{DateTime, Local, NaiveDateTime, TimeDelta};
use nom_exif::{ExifTag, MediaParser, MediaSource};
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
    /// Archivos que no son fotos ni videos. Solo Respaldo de campo los copia.
    pub other_count: usize,
    pub total_files: usize,
    pub total_bytes: u64,
    pub already_ingested: usize,
    pub new_files: usize,
    pub safe_to_format: bool,
    pub camera_model: Option<String>,
    pub first_capture: Option<String>,
    pub last_capture: Option<String>,
}

/// Una tarjeta (o carpeta) de una cámara dentro de un evento multicámara.
#[derive(Debug, Deserialize, Clone)]
pub struct CardSource {
    pub path: String,
    #[serde(default)]
    pub camera: String,
}

#[derive(Debug, Deserialize)]
pub struct IngestRequest {
    pub source_path: String,
    #[serde(default)]
    pub sources: Vec<CardSource>,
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
    pub notes: Vec<String>,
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

fn build_file_prefix(year: u64, client_or_event: &str, session_name: &str) -> String {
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
    format!("{} - {} - {} - ", year, clean_client, clean_session)
}

fn build_file_name(
    year: u64,
    client_or_event: &str,
    session_name: &str,
    sequence_number: usize,
    extension: &str,
) -> String {
    let prefix = build_file_prefix(year, client_or_event, session_name);
    let clean_ext = extension.trim_start_matches('.').to_lowercase();
    format!("{}{:04}.{}", prefix, sequence_number, clean_ext)
}

/// Devuelve el siguiente número de secuencia libre en `dir` para los archivos
/// cuyo nombre empieza con `prefix`. Si la carpeta no existe, devuelve 1.
/// Ignora mayúsculas/minúsculas porque Windows y macOS tampoco las distinguen.
fn next_sequence_in_dir(dir: &Path, prefix: &str) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 1;
    };
    let prefix = prefix.to_lowercase();
    let mut max_seq: usize = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if let Some(seq) = stem
            .to_lowercase()
            .strip_prefix(&prefix)
            .and_then(|rest| rest.parse::<usize>().ok())
        {
            max_seq = max_seq.max(seq);
        }
    }
    max_seq + 1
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
    /// XML, audio, índices de la cámara y cualquier otro archivo.
    Other,
}

impl MediaKind {
    fn is_photo(self) -> bool {
        matches!(self, MediaKind::Raw | MediaKind::Jpg)
    }

    fn of(path: &Path) -> Self {
        match path.extension().and_then(|e| e.to_str()) {
            Some(ext) if is_raw_extension(ext) => MediaKind::Raw,
            Some(ext) if is_jpg_extension(ext) => MediaKind::Jpg,
            Some(ext) if is_video_extension(ext) => MediaKind::Video,
            _ => MediaKind::Other,
        }
    }

    /// Respaldo de campo copia todo; los otros modos, solo fotos y videos.
    fn is_wanted(self, full_copy: bool, include_jpg: bool) -> bool {
        match self {
            _ if full_copy => true,
            MediaKind::Raw | MediaKind::Video => true,
            MediaKind::Jpg => include_jpg,
            MediaKind::Other => false,
        }
    }
}

/// Un archivo por copiar, con la tarjeta y la cámara de donde viene.
struct SourceFile {
    path: PathBuf,
    root: PathBuf,
    camera: String,
    kind: MediaKind,
    captured: Option<NaiveDateTime>,
}

/// Fecha de modificación del archivo, en hora local.
fn modified_time(path: &Path) -> Option<NaiveDateTime> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    Some(DateTime::<Local>::from(modified).naive_local())
}

/// Hora de captura y modelo de cámara. En fotos usa el EXIF; en videos, y en
/// fotos cuyo EXIF no se pueda leer, usa la fecha del archivo.
fn capture_info(
    parser: &mut MediaParser,
    path: &Path,
    kind: MediaKind,
) -> (Option<NaiveDateTime>, Option<String>) {
    if !kind.is_photo() {
        return (modified_time(path), None);
    }
    let exif: Option<nom_exif::Exif> = MediaSource::open(path)
        .ok()
        .and_then(|source| parser.parse_exif(source).ok())
        .map(Into::into);
    let Some(exif) = exif else {
        return (modified_time(path), None);
    };

    let model = exif
        .get(ExifTag::Model)
        .and_then(|v| v.as_str())
        .map(|s| s.trim_matches(['\0', ' ']).to_string())
        .filter(|s| !s.is_empty());
    // "72" significa 0.72 segundos; ordena las ráfagas dentro del mismo segundo.
    let millis = exif
        .get(ExifTag::SubSecTimeOriginal)
        .and_then(|v| v.as_str())
        .and_then(|s| format!("0.{}", s.trim_matches(['\0', ' '])).parse::<f64>().ok())
        .map(|f| (f * 1000.0) as i64)
        .unwrap_or(0);
    let captured = exif
        .get(ExifTag::DateTimeOriginal)
        .and_then(|v| v.as_datetime())
        .map(|d| d.into_naive() + TimeDelta::milliseconds(millis))
        .or_else(|| modified_time(path));
    (captured, model)
}

/// Carpetas y archivos que crea el sistema operativo, no la cámara.
fn is_system_item(name: &str) -> bool {
    name.starts_with("._")
        || matches!(
            name.to_lowercase().as_str(),
            "system volume information"
                | "$recycle.bin"
                | ".trashes"
                | ".spotlight-v100"
                | ".fseventsd"
                | ".temporaryitems"
                | ".ds_store"
                | "thumbs.db"
                | "desktop.ini"
        )
}

/// Todo lo que contiene una tarjeta. Lo que no se pueda leer queda en `errors`
/// para que una copia incompleta nunca parezca completa.
#[derive(Default)]
struct CardContents {
    files: Vec<(PathBuf, MediaKind)>,
    dirs: Vec<PathBuf>,
    errors: Vec<String>,
}

impl CardContents {
    fn read(root: &Path) -> Self {
        let mut contents = Self::default();
        contents.walk(root);
        contents.files.sort_by(|a, b| a.0.cmp(&b.0));
        contents
    }

    fn walk(&mut self, dir: &Path) {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => {
                self.errors
                    .push(format!("No se pudo leer la carpeta {}: {}", dir.display(), e));
                return;
            }
        };
        for entry in entries {
            let path = match entry {
                Ok(entry) => entry.path(),
                Err(e) => {
                    self.errors
                        .push(format!("No se pudo leer un elemento de {}: {}", dir.display(), e));
                    continue;
                }
            };
            let name = path.file_name().map(|n| n.to_string_lossy().to_string());
            if name.is_some_and(|n| is_system_item(&n)) {
                continue;
            }
            if path.is_dir() {
                self.dirs.push(path.clone());
                self.walk(&path);
            } else {
                let kind = MediaKind::of(&path);
                self.files.push((path, kind));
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

fn same_content(a: &Path, b: &Path) -> bool {
    let size = |p: &Path| fs::metadata(p).map(|m| m.len()).ok();
    if size(a).is_none() || size(a) != size(b) {
        return false;
    }
    matches!((hash_file_xxh64(a), hash_file_xxh64(b)), (Ok(x), Ok(y)) if x == y)
}

/// Copia `src` a `dst` y verifica el resultado. Nunca reemplaza un archivo
/// distinto: si `dst` ya existe solo se acepta cuando el contenido es idéntico.
/// Se escribe en un archivo temporal que toma el nombre final al verificarse.
fn copy_and_verify(src: &Path, dst: &Path) -> Result<(u64, u64), String> {
    if dst.exists() {
        if same_content(src, dst) {
            let bytes = fs::metadata(dst).map_err(|e| e.to_string())?.len();
            let hash = hash_file_xxh64(dst).map_err(|e| e.to_string())?;
            return Ok((bytes, hash));
        }
        return Err(format!(
            "Ya existe otro archivo con ese nombre y no se sobrescribió: {}",
            dst.display()
        ));
    }

    let mut tmp = dst.as_os_str().to_owned();
    tmp.push(".cardexpart");
    let tmp = PathBuf::from(tmp);
    let result = copy_to_temp(src, &tmp).and_then(|ok| {
        // En Windows el antivirus puede retener el archivo un instante.
        let mut attempts = 0;
        while let Err(e) = fs::rename(&tmp, dst) {
            attempts += 1;
            if attempts >= 10 {
                return Err(e.to_string());
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        Ok(ok)
    });
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn copy_to_temp(src: &Path, dst: &Path) -> Result<(u64, u64), String> {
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

    // Conserva la fecha original: sirve para ordenar los videos de un evento.
    if let Ok(modified) = src_file.metadata().and_then(|m| m.modified()) {
        let _ = dst_file.set_modified(modified);
    }
    dst_file.sync_all().map_err(|e| e.to_string())?;
    drop(dst_file);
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
async fn scan_card(
    path: String,
    include_jpg: bool,
    include_times: Option<bool>,
    full_copy: Option<bool>,
) -> Result<ScanResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = Path::new(&path);
        if !root.exists() {
            return Err(format!("La ruta no existe: {}", path));
        }

        let full_copy = full_copy.unwrap_or(false);
        let mut files = CardContents::read(root).files;
        let other_count = files
            .iter()
            .filter(|(_, kind)| matches!(kind, MediaKind::Other))
            .count();
        files.retain(|(_, kind)| kind.is_wanted(full_copy, include_jpg));

        let mut raw_count = 0;
        let mut jpg_count = 0;
        let mut video_count = 0;
        let mut total_bytes = 0;

        for (file_path, kind) in &files {
            match kind {
                MediaKind::Raw => raw_count += 1,
                MediaKind::Jpg => jpg_count += 1,
                MediaKind::Video => video_count += 1,
                MediaKind::Other => {}
            }
            if let Ok(meta) = fs::metadata(file_path) {
                total_bytes += meta.len();
            }
        }

        let photo_count = raw_count + jpg_count;
        let total_files = files.len();

        // Solo para multicámara: horario que cubre la tarjeta y modelo de cámara.
        let mut camera_model = None;
        let mut times = Vec::new();
        if include_times.unwrap_or(false) {
            let mut parser = MediaParser::new();
            for (file_path, kind) in &files {
                if photo_count > 0 && !kind.is_photo() {
                    continue;
                }
                let (captured, model) = capture_info(&mut parser, file_path, *kind);
                times.extend(captured);
                camera_model = camera_model.or(model);
            }
        }
        let as_text = |t: &NaiveDateTime| t.format("%Y-%m-%dT%H:%M:%S").to_string();

        Ok(ScanResult {
            raw_count,
            jpg_count,
            photo_count,
            video_count,
            other_count,
            total_files,
            total_bytes,
            already_ingested: 0,
            new_files: total_files,
            safe_to_format: false,
            camera_model,
            first_capture: times.iter().min().map(as_text),
            last_capture: times.iter().max().map(as_text),
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn start_ingest(app: AppHandle, request: IngestRequest) -> Result<IngestSummary, String> {
    let is_multicam = request.workflow == "multicam";
    let cards = if is_multicam && !request.sources.is_empty() {
        request.sources.clone()
    } else {
        vec![CardSource {
            path: request.source_path.clone(),
            camera: String::new(),
        }]
    };

    let mut roots: Vec<PathBuf> = Vec::new();
    for card in &cards {
        let path = PathBuf::from(&card.path);
        if !path.exists() {
            return Err(format!("La ruta de origen no existe: {}", card.path));
        }
        let root = fs::canonicalize(&path).unwrap_or(path);
        if roots
            .iter()
            .any(|r| r.starts_with(&root) || root.starts_with(r))
        {
            return Err(format!(
                "La tarjeta {} está repetida o dentro de otra de la lista.",
                card.path
            ));
        }
        roots.push(root);
    }

    // Respaldo de campo es una copia completa: todos los archivos y carpetas.
    let full_copy = request.workflow == "backup";
    let mut errors: Vec<String> = Vec::new();
    let mut card_dirs: Vec<PathBuf> = Vec::new();
    let mut files: Vec<SourceFile> = Vec::new();
    for card in &cards {
        let root = PathBuf::from(&card.path);
        let contents = CardContents::read(&root);
        errors.extend(contents.errors);
        if full_copy {
            card_dirs.extend(contents.dirs.iter().filter_map(|d| {
                d.strip_prefix(&root).ok().map(Path::to_path_buf)
            }));
        }
        let mut found = contents.files;
        found.retain(|(_, kind)| kind.is_wanted(full_copy, request.include_jpg));
        files.extend(found.into_iter().map(|(path, kind)| SourceFile {
            path,
            root: root.clone(),
            camera: card.camera.trim().to_string(),
            kind,
            captured: None,
        }));
    }

    // Multicámara: se intercalan todas las cámaras por hora de captura. El orden
    // es estable, así que a igual hora se respeta el orden dentro de la tarjeta.
    if is_multicam {
        let _ = app.emit(
            "ingest-progress",
            IngestProgress {
                current_file: String::new(),
                processed_files: 0,
                total_files: files.len(),
                processed_bytes: 0,
                total_bytes: 0,
                speed_mbps: 0.0,
                status: "Ordenando por hora de captura...".to_string(),
            },
        );
        let mut parser = MediaParser::new();
        for file in &mut files {
            file.captured = capture_info(&mut parser, &file.path, file.kind).0;
        }
        files.sort_by_key(|f| f.captured.unwrap_or(NaiveDateTime::MAX));
    }

    let total_files = files.len();
    let total_bytes: u64 = files
        .iter()
        .filter_map(|f| fs::metadata(&f.path).ok().map(|m| m.len()))
        .sum();

    let year = request
        .year
        .filter(|&y| y > 1900)
        .unwrap_or_else(current_year);

    let backup_photos_root = request.backup_photos_dest.trim().to_string();
    let backup_videos_root = request.backup_videos_dest.trim().to_string();

    let mut history = load_history();

    let event_dir = |root: &str| {
        PathBuf::from(root)
            .join(&request.client)
            .join(&request.event)
    };

    // Raíz del backup adicional para fotos o videos, si está activado. Respaldo
    // de campo guarda la tarjeta completa en un solo lugar, sin dividirla.
    let backup_root = |is_photo: bool| -> Option<&str> {
        let root = if is_photo || full_copy {
            backup_photos_root.as_str()
        } else {
            backup_videos_root.as_str()
        };
        (request.backup_enabled && !root.is_empty()).then_some(root)
    };

    // La numeración sigue después del número más alto que exista en el disco
    // principal O en el backup, para que ambos usen siempre el mismo nombre.
    let seq_prefix = build_file_prefix(year, &request.client, &request.event);
    let next_sequence = |is_photo: bool| -> usize {
        let (root, sub) = if is_photo {
            (&request.photos_dest, "Fotos")
        } else {
            (&request.videos_dest, "Videos")
        };
        let primary = next_sequence_in_dir(&event_dir(root).join(sub), &seq_prefix);
        let backup = backup_root(is_photo)
            .map(|r| next_sequence_in_dir(&event_dir(r).join(sub), &seq_prefix))
            .unwrap_or(1);
        primary.max(backup)
    };
    let mut photo_seq = next_sequence(true);
    let mut video_seq = next_sequence(false);

    // Respaldo de campo: los archivos conservan su nombre original. Si en el
    // evento ya hay archivos distintos con esos nombres, esta tarjeta va
    // completa a "Tarjeta 2", "Tarjeta 3"... en el principal y en el backup.
    let mut notes: Vec<String> = Vec::new();
    let mut card_dir = PathBuf::new();
    if full_copy {
        let mut n = 1;
        while files.iter().any(|f| {
            let rel = f.path.strip_prefix(&f.root).unwrap_or(&f.path);
            let is_photo = f.kind.is_photo();
            std::iter::once(request.photos_dest.as_str())
                .chain(backup_root(is_photo))
                .map(|root| event_dir(root).join(&card_dir).join(rel))
                .any(|dst| dst.exists() && !same_content(&f.path, &dst))
        }) {
            n += 1;
            card_dir = PathBuf::from(format!("Tarjeta {}", n));
        }
        if n > 1 {
            notes.push(format!(
                "Este evento ya tenía archivos distintos con los mismos nombres. Para no sobrescribirlos, esta tarjeta se guardó en la subcarpeta \"Tarjeta {}\".",
                n
            ));
        }
        // Las carpetas vacías también forman parte de la estructura de la tarjeta.
        for root in std::iter::once(request.photos_dest.as_str()).chain(backup_root(true)) {
            for dir in &card_dirs {
                let target = event_dir(root).join(&card_dir).join(dir);
                if let Err(e) = fs::create_dir_all(&target) {
                    errors.push(format!("No se pudo crear {}: {}", target.display(), e));
                }
            }
        }
    }

    let mut processed_files = 0;
    let mut processed_bytes: u64 = 0;
    let mut verified_ok = 0;
    let mut report_lines: Vec<String> = vec![
        "=== Cardex RSP - Reporte de Ingesta ===".to_string(),
        format!("Cliente: {}", request.client),
        format!("Evento: {}", request.event),
        format!("Año: {}", year),
        format!("Flujo: {}", request.workflow),
        format!(
            "Origen: {}",
            cards
                .iter()
                .map(|c| {
                    if c.camera.trim().is_empty() {
                        c.path.clone()
                    } else {
                        format!("{} ({})", c.camera.trim(), c.path)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
        format!(
            "Backup adicional: {}",
            if request.backup_enabled { "Sí" } else { "No" }
        ),
        format!("Total archivos: {}", total_files),
    ];
    report_lines.extend(notes.iter().map(|n| format!("Nota: {}", n)));
    report_lines.extend(errors.iter().map(|e| format!("[ERROR] {}", e)));
    report_lines.push("----------------------------------------".to_string());

    let start_time = Instant::now();

    for source in &files {
        let file_path = &source.path;
        let is_photo = source.kind.is_photo();
        let file_name = file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("archivo");
        // En multicámara dos tarjetas pueden traer el mismo nombre original:
        // el reporte indica también la cámara y la hora de captura.
        let mut original_name = file_name.to_string();
        if !source.camera.is_empty() {
            original_name = format!("[{}] {}", source.camera, original_name);
        }
        if let Some(captured) = source.captured {
            original_name = format!(
                "{} ({})",
                original_name,
                captured.format("%Y-%m-%d %H:%M:%S")
            );
        }

        let ext = file_path.extension().and_then(|e| e.to_str()).unwrap_or("");

        // El backup recibe exactamente la misma ruta y nombre que el principal.
        let (dest_root, rel_dest) = if full_copy {
            let rel = file_path.strip_prefix(&source.root).unwrap_or(file_path);
            (&request.photos_dest, card_dir.join(rel))
        } else if is_photo {
            let name = build_file_name(year, &request.client, &request.event, photo_seq, ext);
            photo_seq += 1;
            (&request.photos_dest, Path::new("Fotos").join(name))
        } else {
            let name = build_file_name(year, &request.client, &request.event, video_seq, ext);
            video_seq += 1;
            (&request.videos_dest, Path::new("Videos").join(name))
        };
        let dest_path = event_dir(dest_root).join(&rel_dest);
        let backup_path = backup_root(is_photo).map(|root| event_dir(root).join(&rel_dest));

        let _ = app.emit(
            "ingest-progress",
            IngestProgress {
                current_file: file_name.to_string(),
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

        match copy_and_verify(file_path, &dest_path) {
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
                            current_file: file_name.to_string(),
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
    let mut report_file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&report_path)
        .map_err(|e| e.to_string())?;
    writeln!(report_file, "\n{}\n", report_lines.join("\n")).map_err(|e| e.to_string())?;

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
        notes,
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