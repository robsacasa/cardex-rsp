import { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getVersion } from "@tauri-apps/api/app";
import { open } from "@tauri-apps/plugin-dialog";
import { check } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import {
  ShieldCheck,
  HardDrive,
  Camera,
  Image as ImageIcon,
  Film,
  Layers,
  FolderOpen,
  RefreshCw,
  Play,
  AlertCircle,
  CheckCircle2,
  Loader2,
  Scan,
  Download,
  Clock,
  Plus,
  X,
} from "lucide-react";
import { getCurrentYear } from "./engines/renamer";

type WorkflowType = "backup" | "single" | "multicam";

interface ScanResult {
  raw_count: number;
  jpg_count: number;
  photo_count: number;
  video_count: number;
  other_count: number;
  total_files: number;
  total_bytes: number;
  already_ingested: number;
  new_files: number;
  safe_to_format: boolean;
  camera_model: string | null;
  first_capture: string | null;
  last_capture: string | null;
}

// Una tarjeta de una cámara dentro de un evento multicámara
interface CameraCard {
  path: string;
  camera: string;
  scan: ScanResult;
}

interface IngestProgress {
  current_file: string;
  processed_files: number;
  total_files: number;
  processed_bytes: number;
  total_bytes: number;
  speed_mbps: number;
  status: string;
}

interface IngestSummary {
  total_files: number;
  total_bytes: number;
  verified_ok: number;
  errors: string[];
  notes: string[];
  report_path: string;
}

function formatBytes(bytes: number): string {
  if (bytes === 0) return "0.00 GB";
  const gb = bytes / (1024 * 1024 * 1024);
  if (gb >= 0.01) return `${gb.toFixed(2)} GB`;
  const mb = bytes / (1024 * 1024);
  return `${mb.toFixed(1)} MB`;
}

// "2026-12-28T14:02:10" -> "28/12/2026 14:02"
function formatCapture(value: string): string {
  const [date, time] = value.split("T");
  return `${date.split("-").reverse().join("/")} ${time.slice(0, 5)}`;
}

// El horario de la tarjeta no se cruza con el de ninguna otra: posible reloj mal puesto
function isClockSuspicious(card: CameraCard, all: CameraCard[]): boolean {
  const { first_capture: first, last_capture: last } = card.scan;
  const others = all.filter(
    (c) => c !== card && c.scan.first_capture && c.scan.last_capture
  );
  if (!first || !last || others.length === 0) return false;
  return !others.some(
    (c) => first <= c.scan.last_capture! && last >= c.scan.first_capture!
  );
}

const STORAGE_BACKUP_PHOTOS = "cardex_backup_photos_dest";
const STORAGE_BACKUP_VIDEOS = "cardex_backup_videos_dest";

export default function App() {
  const currentYear = getCurrentYear();

  const [workflow, setWorkflow] = useState<WorkflowType>("single");
  const [sourcePath, setSourcePath] = useState<string>("");
  const [drives, setDrives] = useState<string[]>([]);
  const [client, setClient] = useState<string>("");
  const [event, setEvent] = useState<string>("");
  const [photosDest, setPhotosDest] = useState<string>("");
  const [videosDest, setVideosDest] = useState<string>("");
  const [includeJpg, setIncludeJpg] = useState<boolean>(true);

  // Evento multicámara: una entrada por tarjeta
  const [cards, setCards] = useState<CameraCard[]>([]);
  const [clocksConfirmed, setClocksConfirmed] = useState<boolean>(false);

  // Backup opcional
  const [enableBackup, setEnableBackup] = useState<boolean>(false);
  const [backupPhotosDest, setBackupPhotosDest] = useState<string>(() => {
    try {
      return localStorage.getItem(STORAGE_BACKUP_PHOTOS) || "";
    } catch {
      return "";
    }
  });
  const [backupVideosDest, setBackupVideosDest] = useState<string>(() => {
    try {
      return localStorage.getItem(STORAGE_BACKUP_VIDEOS) || "";
    } catch {
      return "";
    }
  });

  // Updater
  const [appVersion, setAppVersion] = useState<string>("");
  const [isCheckingUpdate, setIsCheckingUpdate] = useState<boolean>(false);
  const [updateMessage, setUpdateMessage] = useState<string | null>(null);

  const [isScanning, setIsScanning] = useState<boolean>(false);
  const [scanResult, setScanResult] = useState<ScanResult | null>(null);
  const [error, setError] = useState<string | null>(null);

  const [isIngesting, setIsIngesting] = useState<boolean>(false);
  const [progress, setProgress] = useState<IngestProgress | null>(null);
  const [summary, setSummary] = useState<IngestSummary | null>(null);

  const isMulticam = workflow === "multicam";
  const isFieldBackup = workflow === "backup";

  // En multicámara, los contadores suman todas las tarjetas de la lista
  const sum = (key: "raw_count" | "jpg_count" | "video_count" | "other_count" | "total_files" | "total_bytes") =>
    cards.reduce((total, c) => total + c.scan[key], 0);
  const activeScan = !isMulticam
    ? scanResult
    : cards.length > 0
    ? {
        raw_count: sum("raw_count"),
        jpg_count: sum("jpg_count"),
        video_count: sum("video_count"),
        other_count: sum("other_count"),
        total_files: sum("total_files"),
        total_bytes: sum("total_bytes"),
      }
    : null;

  // Cada modo cuenta archivos distintos: hay que escanear de nuevo al cambiar
  function changeWorkflow(next: WorkflowType) {
    if (next === workflow) return;
    setWorkflow(next);
    setScanResult(null);
  }

  useEffect(() => {
    detectDrives();
    getVersion().then(setAppVersion).catch(() => {});

    const unlistenPromise = listen<IngestProgress>("ingest-progress", (e) => {
      setProgress(e.payload);
    });

    return () => {
      unlistenPromise.then((unlisten) => unlisten());
    };
  }, []);

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_BACKUP_PHOTOS, backupPhotosDest);
    } catch {
      // ignore
    }
  }, [backupPhotosDest]);

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_BACKUP_VIDEOS, backupVideosDest);
    } catch {
      // ignore
    }
  }, [backupVideosDest]);

  async function detectDrives() {
    try {
      const list = await invoke<string[]>("list_drives");
      setDrives(list);
      if (!sourcePath && list.length > 0) {
        setSourcePath(list[list.length - 1]);
      }
    } catch (err) {
      console.error("Error detectando unidades:", err);
    }
  }

  async function pickFolder(setter: (val: string) => void) {
    try {
      const selected = await open({
        directory: true,
        multiple: false,
      });
      if (typeof selected === "string") {
        setter(selected);
      }
    } catch (err) {
      setError(String(err));
    }
  }

  async function handleCheckUpdates() {
    setError(null);
    setUpdateMessage(null);
    setIsCheckingUpdate(true);
    try {
      const update = await check();
      if (!update) {
        setUpdateMessage("Ya tienes la última versión de Cardex RSP.");
        return;
      }

      const accept = window.confirm(
        `Nueva versión disponible: v${update.version}\n¿Deseas descargarla e instalarla ahora?`
      );
      if (!accept) return;

      setUpdateMessage(`Descargando e instalando v${update.version}...`);
      await update.downloadAndInstall();
      await relaunch();
    } catch (err) {
      console.error("Error al buscar actualizaciones:", err);
      setError(
        "No se pudo verificar si hay actualizaciones. Verifica tu conexión o que el repositorio/release sea público."
      );
    } finally {
      setIsCheckingUpdate(false);
    }
  }

  async function handleScan() {
    if (!sourcePath.trim()) {
      setError("Selecciona o escribe la ruta de la tarjeta de memoria.");
      return;
    }
    if (isMulticam && cards.some((c) => c.path === sourcePath.trim())) {
      setError("Esa tarjeta ya está en la lista.");
      return;
    }
    setError(null);
    setSummary(null);
    setIsScanning(true);
    try {
      const result = await invoke<ScanResult>("scan_card", {
        path: sourcePath.trim(),
        includeJpg,
        includeTimes: isMulticam,
        fullCopy: isFieldBackup,
      });
      if (!isMulticam) {
        setScanResult(result);
      } else if (result.total_files === 0) {
        setError("Esa tarjeta no tiene fotos ni videos.");
      } else {
        const model = result.camera_model ?? "Cámara";
        setCards((prev) => {
          const taken = prev.map((c) => c.camera);
          let camera = model;
          for (let n = 2; taken.includes(camera); n++) camera = `${model} (${n})`;
          return [...prev, { path: sourcePath.trim(), camera, scan: result }];
        });
        setSourcePath("");
      }
    } catch (err) {
      if (!isMulticam) setScanResult(null);
      setError(String(err));
    } finally {
      setIsScanning(false);
    }
  }

  async function handleStartIngest() {
    if (!activeScan || activeScan.total_files === 0) {
      setError("Primero escanea una tarjeta con archivos.");
      return;
    }
    if (!client.trim() || !event.trim()) {
      setError("Ingresa el nombre del Cliente y del Evento / Sesión.");
      return;
    }
    if (!photosDest.trim()) {
      setError(
        isFieldBackup
          ? "Selecciona la carpeta destino raíz."
          : "Selecciona la carpeta destino raíz para Fotos."
      );
      return;
    }
    const finalVideosDest = videosDest.trim() || photosDest.trim();
    const backupPhotos = backupPhotosDest.trim() || backupVideosDest.trim();
    const backupVideos = backupVideosDest.trim() || backupPhotosDest.trim();
    if (enableBackup && !backupPhotos) {
      setError("Activaste el backup adicional: selecciona en qué carpeta guardarlo.");
      return;
    }

    setError(null);
    setSummary(null);
    setIsIngesting(true);
    setProgress({
      current_file: "Preparando...",
      processed_files: 0,
      total_files: activeScan.total_files,
      processed_bytes: 0,
      total_bytes: activeScan.total_bytes,
      speed_mbps: 0,
      status: "Iniciando ingesta...",
    });

    try {
      const res = await invoke<IngestSummary>("start_ingest", {
        request: {
          source_path: sourcePath.trim(),
          sources: isMulticam
            ? cards.map((c) => ({ path: c.path, camera: c.camera.trim() }))
            : [],
          client: client.trim(),
          event: event.trim(),
          year: currentYear,
          photos_dest: photosDest.trim(),
          videos_dest: finalVideosDest,
          workflow,
          include_jpg: includeJpg,
          backup_enabled: enableBackup,
          backup_photos_dest: enableBackup ? backupPhotos : "",
          backup_videos_dest: enableBackup ? backupVideos : "",
        },
      });
      setSummary(res);
      // Obliga a escanear de nuevo: repetir la misma tarjeta crearía duplicados
      setScanResult(null);
      setCards([]);
      setClocksConfirmed(false);
    } catch (err) {
      setError(String(err));
    } finally {
      setIsIngesting(false);
    }
  }

  const canStart =
    !!activeScan &&
    activeScan.total_files > 0 &&
    (!isMulticam || clocksConfirmed) &&
    !isIngesting &&
    !isScanning;

  const progressPercent =
    progress && progress.total_bytes > 0
      ? Math.min(100, Math.round((progress.processed_bytes / progress.total_bytes) * 100))
      : progress && progress.total_files > 0
      ? Math.min(100, Math.round((progress.processed_files / progress.total_files) * 100))
      : 0;

  return (
    <div className="min-h-screen bg-[#0a0b0d] text-zinc-100 p-6 font-sans selection:bg-emerald-500/30">
      <div className="mx-auto max-w-4xl space-y-6">
        {/* Header */}
        <header className="flex flex-wrap items-center justify-between gap-3 border-b border-zinc-800/80 pb-5">
          <div className="flex items-center gap-3.5">
            <div className="flex h-11 w-11 items-center justify-center rounded-xl border border-emerald-500/30 bg-emerald-500/10 text-emerald-400">
              <ShieldCheck className="h-6 w-6" />
            </div>
            <div>
              <h1 className="text-xl font-semibold tracking-tight text-zinc-100">
                Cardex RSP
              </h1>
              <p className="text-xs text-zinc-400">
                Ingesta segura y verificación xxHash64 para fotografía y video
              </p>
            </div>
          </div>

          <div className="flex items-center gap-2">
            <button
              type="button"
              onClick={handleCheckUpdates}
              disabled={isCheckingUpdate}
              className="flex items-center gap-1.5 rounded-md border border-zinc-700 bg-zinc-900 px-3 py-1.5 text-xs text-zinc-200 transition hover:bg-zinc-800 disabled:opacity-50"
            >
              {isCheckingUpdate ? (
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <Download className="h-3.5 w-3.5" />
              )}
              {isCheckingUpdate ? "Buscando..." : "Buscar actualización"}
            </button>
            {appVersion && (
              <span className="rounded-md border border-zinc-800 bg-zinc-900 px-2.5 py-1.5 font-mono text-xs text-zinc-400">
                v{appVersion}
              </span>
            )}
          </div>
        </header>

        {/* Mensaje de actualización */}
        {updateMessage && (
          <div className="flex items-center justify-between rounded-xl border border-emerald-500/30 bg-emerald-950/20 px-4 py-2.5 text-xs text-emerald-300">
            <span>{updateMessage}</span>
            <button
              type="button"
              onClick={() => setUpdateMessage(null)}
              className="text-zinc-400 hover:text-zinc-200"
            >
              Cerrar
            </button>
          </div>
        )}

        {/* 1. Flujo de trabajo */}
        <section className="space-y-3">
          <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-500">
            1. Flujo de trabajo
          </h2>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <button
              type="button"
              onClick={() => changeWorkflow("backup")}
              className={`rounded-xl border p-4 text-left transition ${
                workflow === "backup"
                  ? "border-emerald-500/70 bg-emerald-950/20"
                  : "border-zinc-800 bg-zinc-900/40 hover:border-zinc-700"
              }`}
            >
              <div className="flex items-center gap-2 font-medium text-zinc-100">
                <HardDrive
                  className={`h-4 w-4 ${
                    workflow === "backup" ? "text-emerald-400" : "text-zinc-400"
                  }`}
                />
                Respaldo de campo
              </div>
              <p className="mt-1.5 text-xs text-zinc-400">
                Copia completa de la tarjeta: todos sus archivos, con sus carpetas y nombres.
              </p>
            </button>

            <button
              type="button"
              onClick={() => changeWorkflow("single")}
              className={`rounded-xl border p-4 text-left transition ${
                workflow === "single"
                  ? "border-emerald-500/70 bg-emerald-950/20"
                  : "border-zinc-800 bg-zinc-900/40 hover:border-zinc-700"
              }`}
            >
              <div className="flex items-center gap-2 font-medium text-zinc-100">
                <Camera
                  className={`h-4 w-4 ${
                    workflow === "single" ? "text-emerald-400" : "text-zinc-400"
                  }`}
                />
                Tarjeta individual
              </div>
              <p className="mt-1.5 text-xs text-zinc-400">
                Separa Fotos y Videos en Cliente/Evento/Fotos|Videos.
              </p>
            </button>

            <button
              type="button"
              onClick={() => changeWorkflow("multicam")}
              className={`rounded-xl border p-4 text-left transition ${
                workflow === "multicam"
                  ? "border-emerald-500/70 bg-emerald-950/20"
                  : "border-zinc-800 bg-zinc-900/40 hover:border-zinc-700"
              }`}
            >
              <div className="flex items-center gap-2 font-medium text-zinc-100">
                <Layers
                  className={`h-4 w-4 ${
                    workflow === "multicam" ? "text-emerald-400" : "text-zinc-400"
                  }`}
                />
                Evento multicámara
              </div>
              <p className="mt-1.5 text-xs text-zinc-400">
                Junta las tarjetas de varias cámaras y las ordena por hora de captura.
              </p>
            </button>
          </div>

          {isMulticam && (
            <div className="flex items-start gap-2.5 rounded-xl border border-amber-500/40 bg-amber-950/20 p-4 text-xs text-amber-200">
              <Clock className="mt-0.5 h-4 w-4 shrink-0 text-amber-400" />
              <div className="space-y-1.5">
                <p className="text-sm font-medium text-amber-100">
                  Todas las cámaras deben tener la misma fecha y hora desde antes del evento.
                </p>
                <p>
                  Cardex ordena y numera las fotos según la hora que guardó cada
                  cámara. Si una estaba mal, sus fotos quedan fuera de lugar.
                </p>
                <p>
                  ¿No las sincronizaste? Usa{" "}
                  <button
                    type="button"
                    onClick={() => changeWorkflow("single")}
                    className="font-medium text-amber-100 underline underline-offset-2 hover:text-white"
                  >
                    Tarjeta individual
                  </button>{" "}
                  con cada tarjeta: se numeran una después de otra, sin mezclarse.
                </p>
              </div>
            </div>
          )}
        </section>

        {/* 2. Tarjeta de memoria y proyecto */}
        <section className="space-y-4 rounded-2xl border border-zinc-800/80 bg-zinc-900/30 p-5">
          <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-500">
            2. Tarjeta de memoria y proyecto
          </h2>

          {/* Origen + botones */}
          <div className="flex flex-col gap-2.5 sm:flex-row">
            <input
              type="text"
              value={sourcePath}
              onChange={(e) => setSourcePath(e.target.value)}
              placeholder="Ej. L:\"
              list="detected-drives"
              className="flex-1 rounded-lg border border-zinc-800 bg-zinc-950/80 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-600 focus:border-emerald-500/60 focus:outline-none"
            />
            <datalist id="detected-drives">
              {drives.map((d) => (
                <option key={d} value={d} />
              ))}
            </datalist>

            <div className="flex gap-2">
              <button
                type="button"
                onClick={() => pickFolder(setSourcePath)}
                className="flex items-center gap-1.5 rounded-lg border border-zinc-700 bg-zinc-900 px-3.5 py-2.5 text-sm text-zinc-200 transition hover:bg-zinc-800"
              >
                <FolderOpen className="h-4 w-4" />
                Browse
              </button>
              <button
                type="button"
                onClick={detectDrives}
                className="flex items-center gap-1.5 rounded-lg border border-zinc-700 bg-zinc-900 px-3.5 py-2.5 text-sm text-zinc-200 transition hover:bg-zinc-800"
              >
                <RefreshCw className="h-4 w-4" />
                Detectar
              </button>
              <button
                type="button"
                onClick={handleScan}
                disabled={isScanning}
                className="flex items-center gap-1.5 rounded-lg bg-zinc-100 px-4 py-2.5 text-sm font-medium text-zinc-950 transition hover:bg-white disabled:opacity-50"
              >
                {isScanning ? (
                  <Loader2 className="h-4 w-4 animate-spin" />
                ) : isMulticam ? (
                  <Plus className="h-4 w-4" />
                ) : (
                  <Scan className="h-4 w-4" />
                )}
                {isScanning
                  ? "Escaneando..."
                  : isMulticam
                  ? "Agregar tarjeta"
                  : "Escanear tarjeta"}
              </button>
            </div>
          </div>

          {/* Tarjetas del evento multicámara */}
          {isMulticam && (
            <div className="space-y-2.5">
              {cards.map((card) => (
                <div
                  key={card.path}
                  className="space-y-2 rounded-xl border border-zinc-800/80 bg-zinc-950/40 p-3.5"
                >
                  <div className="flex items-center gap-2.5">
                    <Camera className="h-4 w-4 shrink-0 text-emerald-400" />
                    <input
                      type="text"
                      aria-label={`Nombre de la cámara de ${card.path}`}
                      value={card.camera}
                      disabled={isIngesting}
                      onChange={(e) => {
                        const camera = e.target.value;
                        setCards((prev) =>
                          prev.map((c) => (c.path === card.path ? { ...c, camera } : c))
                        );
                      }}
                      placeholder="Ej. Cámara A"
                      className="min-w-0 flex-1 rounded-lg border border-zinc-800 bg-zinc-950/80 px-3 py-2 text-sm text-zinc-100 placeholder-zinc-600 focus:border-emerald-500/60 focus:outline-none"
                    />
                    <button
                      type="button"
                      aria-label={`Quitar ${card.camera || card.path}`}
                      disabled={isIngesting}
                      onClick={() =>
                        setCards((prev) => prev.filter((c) => c.path !== card.path))
                      }
                      className="rounded-lg p-2 text-zinc-400 transition hover:bg-zinc-800 hover:text-zinc-100 disabled:opacity-50"
                    >
                      <X className="h-4 w-4" />
                    </button>
                  </div>
                  <div className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-zinc-400">
                    <span className="break-all font-mono">{card.path}</span>
                    <span>
                      {card.scan.photo_count} fotos, {card.scan.video_count} videos
                    </span>
                    {card.scan.first_capture && card.scan.last_capture && (
                      <span className="text-zinc-200">
                        De {formatCapture(card.scan.first_capture)} a{" "}
                        {formatCapture(card.scan.last_capture)}
                      </span>
                    )}
                  </div>
                  {isClockSuspicious(card, cards) && (
                    <p className="flex items-start gap-1.5 text-xs text-amber-300">
                      <AlertCircle className="mt-px h-3.5 w-3.5 shrink-0" />
                      Su horario no coincide con el de ninguna otra tarjeta. Revisa que
                      esta cámara tuviera bien la fecha y la hora.
                    </p>
                  )}
                </div>
              ))}

              <p className="text-xs text-zinc-400">
                Agrega todas las tarjetas antes de iniciar. Si solo tienes un lector,
                copia antes cada tarjeta con Respaldo de campo, cada una con un nombre
                de evento distinto, y agrega aquí esas carpetas.
              </p>

              {cards.length > 0 && (
                <label className="flex cursor-pointer items-start gap-2.5 text-sm text-zinc-200">
                  <input
                    type="checkbox"
                    checked={clocksConfirmed}
                    onChange={(e) => setClocksConfirmed(e.target.checked)}
                    className="mt-0.5 h-4 w-4 shrink-0 rounded border-zinc-700 bg-zinc-900 accent-emerald-500"
                  />
                  Confirmo que todas las cámaras tenían la misma fecha y hora antes del
                  evento
                </label>
              )}
            </div>
          )}

          {/* Cliente y Evento */}
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <label className="text-xs text-zinc-400">Cliente</label>
              <input
                type="text"
                value={client}
                onChange={(e) => setClient(e.target.value)}
                placeholder="Ej. Casa del Jade"
                className="w-full rounded-lg border border-zinc-800 bg-zinc-950/80 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-600 focus:border-emerald-500/60 focus:outline-none"
              />
            </div>
            <div className="space-y-1.5">
              <label className="text-xs text-zinc-400">
                Evento / Sesión ({currentYear})
              </label>
              <input
                type="text"
                value={event}
                onChange={(e) => setEvent(e.target.value)}
                placeholder={`Ej. Entrevistas ${currentYear}`}
                className="w-full rounded-lg border border-zinc-800 bg-zinc-950/80 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-600 focus:border-emerald-500/60 focus:outline-none"
              />
            </div>
          </div>

          {/* Destinos */}
          <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <label className="text-xs text-zinc-400">
                {isFieldBackup ? "Destino raíz" : "Destino raíz Fotos"}
              </label>
              <div className="flex gap-2">
                <input
                  type="text"
                  value={photosDest}
                  onChange={(e) => setPhotosDest(e.target.value)}
                  placeholder="Ej. D:\Proyectos"
                  className="flex-1 rounded-lg border border-zinc-800 bg-zinc-950/80 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-600 focus:border-emerald-500/60 focus:outline-none"
                />
                <button
                  type="button"
                  onClick={() => pickFolder(setPhotosDest)}
                  className="rounded-lg border border-zinc-700 bg-zinc-900 px-3.5 py-2.5 text-xs text-zinc-200 transition hover:bg-zinc-800"
                >
                  Browse
                </button>
              </div>
            </div>
            {!isFieldBackup && (
              <div className="space-y-1.5">
                <label className="text-xs text-zinc-400">Destino raíz Videos</label>
                <div className="flex gap-2">
                  <input
                    type="text"
                    value={videosDest}
                    onChange={(e) => setVideosDest(e.target.value)}
                    placeholder="Ej. D:\Proyectos"
                    className="flex-1 rounded-lg border border-zinc-800 bg-zinc-950/80 px-3.5 py-2.5 text-sm text-zinc-100 placeholder-zinc-600 focus:border-emerald-500/60 focus:outline-none"
                  />
                  <button
                    type="button"
                    onClick={() => pickFolder(setVideosDest)}
                    className="rounded-lg border border-zinc-700 bg-zinc-900 px-3.5 py-2.5 text-xs text-zinc-200 transition hover:bg-zinc-800"
                  >
                    Browse
                  </button>
                </div>
              </div>
            )}
          </div>

          {/* Backup opcional */}
          <div className="rounded-xl border border-zinc-800/80 bg-zinc-950/40 p-3.5">
            <label className="flex cursor-pointer items-center gap-2.5 text-sm text-zinc-200 select-none">
              <input
                type="checkbox"
                checked={enableBackup}
                onChange={(e) => setEnableBackup(e.target.checked)}
                className="h-4 w-4 rounded border-zinc-700 bg-zinc-900 accent-emerald-500"
              />
              <span>Hacer backup adicional (opcional)</span>
            </label>
            <p className="mt-1.5 pl-6 text-xs text-zinc-400">
              Cada archivo se guarda con el mismo nombre y carpeta que en el disco
              principal.
            </p>

            {enableBackup && (
              <div className="mt-3 grid grid-cols-1 gap-3 pl-6 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <label className="text-xs text-zinc-400">
                    {isFieldBackup ? "Ruta backup" : "Ruta backup Fotos"}
                  </label>
                  <div className="flex gap-2">
                    <input
                      type="text"
                      value={backupPhotosDest}
                      onChange={(e) => setBackupPhotosDest(e.target.value)}
                      placeholder={isFieldBackup ? "Ej. E:\\Backup" : "Ej. E:\\Backup\\Fotos"}
                      className="flex-1 rounded-lg border border-zinc-800 bg-zinc-950/80 px-3 py-2 text-xs text-zinc-100 placeholder-zinc-600 focus:border-emerald-500/60 focus:outline-none"
                    />
                    <button
                      type="button"
                      onClick={() => pickFolder(setBackupPhotosDest)}
                      className="rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-2 text-xs text-zinc-200 transition hover:bg-zinc-800"
                    >
                      Browse
                    </button>
                  </div>
                </div>

                {!isFieldBackup && (
                  <div className="space-y-1.5">
                    <label className="text-xs text-zinc-400">
                      Ruta backup Videos
                    </label>
                    <div className="flex gap-2">
                      <input
                        type="text"
                        value={backupVideosDest}
                        onChange={(e) => setBackupVideosDest(e.target.value)}
                        placeholder="Ej. E:\Backup\Videos"
                        className="flex-1 rounded-lg border border-zinc-800 bg-zinc-950/80 px-3 py-2 text-xs text-zinc-100 placeholder-zinc-600 focus:border-emerald-500/60 focus:outline-none"
                      />
                      <button
                        type="button"
                        onClick={() => pickFolder(setBackupVideosDest)}
                        className="rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-2 text-xs text-zinc-200 transition hover:bg-zinc-800"
                      >
                        Browse
                      </button>
                    </div>
                  </div>
                )}
              </div>
            )}
          </div>

          {/* Checkbox JPG + botón iniciar */}
          <div className="flex flex-col items-start justify-between gap-4 pt-2 sm:flex-row sm:items-center">
            {isFieldBackup ? (
              <p className="text-sm text-zinc-300">
                Se copian todos los archivos de la tarjeta, también XML y audio.
              </p>
            ) : (
              <label className="flex cursor-pointer items-center gap-2.5 text-sm text-zinc-300">
                <input
                  type="checkbox"
                  checked={includeJpg}
                  onChange={(e) => setIncludeJpg(e.target.checked)}
                  className="h-4 w-4 rounded border-zinc-700 bg-zinc-900 accent-emerald-500"
                />
                Incluir archivos JPG/HEIF junto con los RAW
              </label>
            )}

            <button
              type="button"
              onClick={handleStartIngest}
              disabled={!canStart}
              className={`flex items-center gap-2 rounded-lg px-5 py-2.5 text-sm font-medium transition ${
                canStart
                  ? "bg-emerald-500 text-zinc-950 hover:bg-emerald-400"
                  : "cursor-not-allowed border border-zinc-800 bg-zinc-900 text-zinc-500"
              }`}
            >
              {isIngesting ? (
                <Loader2 className="h-4 w-4 animate-spin" />
              ) : (
                <Play className="h-4 w-4" />
              )}
              {isIngesting ? "Ingestando..." : "Iniciar ingesta segura"}
            </button>
          </div>
        </section>

        {/* Tarjetas de resultado de escaneo (RAW / JPG / Videos) */}
        {activeScan && (
          <div className="rounded-xl border border-emerald-500/30 bg-emerald-950/20 p-4">
            <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
              {/* Tarjeta RAW */}
              <div className="flex items-center gap-3 rounded-lg border border-zinc-800/80 bg-zinc-900/60 p-3">
                <div className="flex h-10 w-10 items-center justify-center rounded-lg bg-emerald-500/10 text-emerald-400">
                  <Camera className="h-5 w-5" />
                </div>
                <div>
                  <div className="text-lg font-semibold leading-tight text-zinc-100">
                    {activeScan.raw_count}
                  </div>
                  <div className="text-xs text-zinc-400">RAW encontrados</div>
                </div>
              </div>

              {/* Tarjeta JPG / HEIF */}
              <div className="flex items-center gap-3 rounded-lg border border-zinc-800/80 bg-zinc-900/60 p-3">
                <div className="flex h-10 w-10 items-center justify-center rounded-lg bg-sky-500/10 text-sky-400">
                  <ImageIcon className="h-5 w-5" />
                </div>
                <div>
                  <div className="text-lg font-semibold leading-tight text-zinc-100">
                    {activeScan.jpg_count}
                  </div>
                  <div className="text-xs text-zinc-400">
                    JPG / HEIF encontrados
                  </div>
                </div>
              </div>

              {/* Tarjeta Videos */}
              <div className="flex items-center gap-3 rounded-lg border border-zinc-800/80 bg-zinc-900/60 p-3">
                <div className="flex h-10 w-10 items-center justify-center rounded-lg bg-violet-500/10 text-violet-400">
                  <Film className="h-5 w-5" />
                </div>
                <div>
                  <div className="text-lg font-semibold leading-tight text-zinc-100">
                    {activeScan.video_count}
                  </div>
                  <div className="text-xs text-zinc-400">Videos encontrados</div>
                </div>
              </div>
            </div>

            <div className="mt-3 flex items-center justify-between border-t border-emerald-500/20 pt-3 text-xs text-zinc-400">
              <span>
                Total detectado:{" "}
                <strong className="text-zinc-200">
                  {activeScan.total_files} archivos
                </strong>
              </span>
              <span className="font-mono text-sm font-semibold text-emerald-400">
                {formatBytes(activeScan.total_bytes)}
              </span>
            </div>
            {activeScan.other_count > 0 && (
              <p
                className={`mt-2 text-xs ${
                  isFieldBackup ? "text-zinc-400" : "text-amber-300"
                }`}
              >
                {isFieldBackup
                  ? `Incluye otros archivos de la cámara (XML, audio, índices): ${activeScan.other_count}.`
                  : `Archivos que no son fotos ni videos (XML, audio, índices): ${activeScan.other_count}. Este modo no los copia; si los necesitas, usa Respaldo de campo.`}
              </p>
            )}
          </div>
        )}

        {/* Barra de progreso de ingesta */}
        {isIngesting && progress && (
          <div className="space-y-2.5 rounded-xl border border-zinc-800 bg-zinc-900/60 p-4">
            <div className="flex items-center justify-between text-xs">
              <span className="font-medium text-zinc-200">{progress.status}</span>
              <span className="font-mono text-emerald-400">
                {progressPercent}% · {progress.speed_mbps.toFixed(1)} MB/s
              </span>
            </div>
            <div className="h-2 w-full overflow-hidden rounded-full bg-zinc-800">
              <div
                className="h-full bg-emerald-500 transition-all duration-200"
                style={{ width: `${progressPercent}%` }}
              />
            </div>
            <div className="flex items-center justify-between text-xs text-zinc-400">
              <span className="truncate max-w-[70%]">{progress.current_file}</span>
              <span>
                {progress.processed_files} / {progress.total_files}
              </span>
            </div>
          </div>
        )}

        {/* Resumen final */}
        {summary && (
          <div className="rounded-xl border border-emerald-500/40 bg-emerald-950/25 p-4 text-sm">
            <div className="flex items-center gap-2 font-medium text-emerald-300">
              <CheckCircle2 className="h-5 w-5" />
              Ingesta completada y verificada con xxHash64
            </div>
            <p className="mt-1.5 text-xs text-zinc-300">
              {summary.verified_ok} de {summary.total_files} archivos copiados y
              verificados ({formatBytes(summary.total_bytes)}). Reporte guardado
              en: <span className="font-mono text-zinc-400">{summary.report_path}</span>
            </p>
            {summary.notes.map((note) => (
              <p key={note} className="mt-2 text-xs text-amber-300">
                {note}
              </p>
            ))}
            {summary.errors.length > 0 && (
              <div className="mt-2 rounded-lg border border-red-500/30 bg-red-950/30 p-2.5 text-xs text-red-300">
                Se encontraron {summary.errors.length} error(es) durante la copia.
                Revisa el reporte.
              </div>
            )}
          </div>
        )}

        {/* Error */}
        {error && (
          <div className="flex items-center gap-2.5 rounded-xl border border-red-500/30 bg-red-950/25 px-4 py-3 text-sm text-red-300">
            <AlertCircle className="h-4 w-4 shrink-0" />
            <span>{error}</span>
          </div>
        )}
      </div>
    </div>
  );
}