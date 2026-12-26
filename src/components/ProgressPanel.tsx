import { useEffect, useState } from 'react';
import { CheckCircle2, Loader2, ShieldCheck } from 'lucide-react';
import { PROGRESS_TIPS } from '../data/tips';

export interface CopyProgressState {
  phase: string;
  percent: number;
  photos_copied: number;
  videos_copied: number;
  bytes_copied: number;
  total_bytes: number;
  speed_mb_s: number;
  current_file: string;
}

interface ProgressPanelProps {
  isRunning: boolean;
  progress: CopyProgressState | null;
  done: boolean;
  reportPath?: string;
}

function formatGB(bytes: number): string {
  return (bytes / (1024 * 1024 * 1024)).toFixed(2);
}

export function ProgressPanel({ isRunning, progress, done, reportPath }: ProgressPanelProps) {
  const [tipIndex, setTipIndex] = useState(0);

  useEffect(() => {
    if (!isRunning) return;
    const timer = setInterval(() => {
      setTipIndex((prev) => (prev + 1) % PROGRESS_TIPS.length);
    }, 6000);
    return () => clearInterval(timer);
  }, [isRunning]);

  if (!isRunning && !done) return null;

  const percent = done ? 100 : Math.min(100, Math.round(progress?.percent ?? 0));

  return (
    <div className="bg-zinc-900/80 border border-zinc-800 rounded-xl p-5 space-y-4">
      <div className="flex items-center justify-between">
        <div className="flex items-center gap-2">
          {done ? (
            <CheckCircle2 className="w-5 h-5 text-emerald-400" />
          ) : (
            <Loader2 className="w-5 h-5 text-emerald-400 animate-spin" />
          )}
          <span className="font-medium text-sm text-zinc-100">
            {done
              ? 'Ingesta y verificación completadas'
              : `Copiando (${progress?.phase === 'backup' ? 'Respaldo' : 'Principal'})...`}
          </span>
        </div>
        <span className="text-sm font-mono text-emerald-400">{percent}%</span>
      </div>

      <div className="w-full h-2.5 bg-zinc-800 rounded-full overflow-hidden">
        <div
          className="h-full bg-emerald-500 transition-all duration-300"
          style={{ width: `${percent}%` }}
        />
      </div>

      {progress && (
        <div className="grid grid-cols-2 md:grid-cols-4 gap-3 text-xs">
          <div className="bg-zinc-950/60 border border-zinc-800/80 rounded-lg p-2.5">
            <div className="text-zinc-500">Fotos copiadas</div>
            <div className="text-zinc-100 font-medium text-sm mt-0.5">{progress.photos_copied}</div>
          </div>
          <div className="bg-zinc-950/60 border border-zinc-800/80 rounded-lg p-2.5">
            <div className="text-zinc-500">Videos copiados</div>
            <div className="text-zinc-100 font-medium text-sm mt-0.5">{progress.videos_copied}</div>
          </div>
          <div className="bg-zinc-950/60 border border-zinc-800/80 rounded-lg p-2.5">
            <div className="text-zinc-500">Velocidad</div>
            <div className="text-zinc-100 font-medium text-sm mt-0.5">
              {progress.speed_mb_s.toFixed(1)} MB/s
            </div>
          </div>
          <div className="bg-zinc-950/60 border border-zinc-800/80 rounded-lg p-2.5">
            <div className="text-zinc-500">Progreso</div>
            <div className="text-zinc-100 font-medium text-sm mt-0.5">
              {formatGB(progress.bytes_copied)} / {formatGB(progress.total_bytes)} GB
            </div>
          </div>
        </div>
      )}

      {!done && progress?.current_file && (
        <div className="text-xs text-zinc-400 truncate font-mono">
          Archivo actual: <span className="text-zinc-200">{progress.current_file}</span>
        </div>
      )}

      {done && reportPath && (
        <div className="flex items-start gap-2 bg-emerald-500/10 border border-emerald-500/30 rounded-lg p-3 text-xs text-emerald-200">
          <ShieldCheck className="w-4 h-4 text-emerald-400 shrink-0 mt-0.5" />
          <div>
            <div className="font-medium">Verificado con xxHash64</div>
            <div className="text-emerald-300/80 font-mono break-all mt-0.5">
              Reporte: {reportPath}
            </div>
          </div>
        </div>
      )}

      {isRunning && (
        <div className="text-xs text-zinc-400 bg-zinc-950/50 border border-zinc-800/70 rounded-lg p-3 italic">
          💡 {PROGRESS_TIPS[tipIndex]}
        </div>
      )}
    </div>
  );
}