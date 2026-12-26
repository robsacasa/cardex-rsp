import { HardDrive, Camera, Layers } from 'lucide-react';
import type { WorkflowOption } from '../types/cardex';

interface WorkflowSelectorProps {
  value: WorkflowOption;
  onChange: (value: WorkflowOption) => void;
}

const OPTIONS: {
  id: WorkflowOption;
  title: string;
  description: string;
  icon: typeof HardDrive;
}[] = [
  {
    id: 'field_backup',
    title: 'Respaldo de campo',
    description: 'Copia exacta de la tarjeta preservando su estructura original.',
    icon: HardDrive,
  },
  {
    id: 'single_card',
    title: 'Tarjeta individual',
    description: 'Separa Fotos y Videos en Cliente/Evento/Fotos|Videos.',
    icon: Camera,
  },
  {
    id: 'multi_card',
    title: 'Evento multicámara',
    description: 'Ordena y consolida varias tarjetas de un mismo evento.',
    icon: Layers,
  },
];

export function WorkflowSelector({ value, onChange }: WorkflowSelectorProps) {
  return (
    <div className="grid grid-cols-1 md:grid-cols-3 gap-3">
      {OPTIONS.map((option) => {
        const Icon = option.icon;
        const active = value === option.id;
        return (
          <button
            key={option.id}
            type="button"
            onClick={() => onChange(option.id)}
            className={`text-left p-4 rounded-xl border transition-all ${
              active
                ? 'bg-emerald-500/10 border-emerald-500 text-zinc-100'
                : 'bg-zinc-900/70 border-zinc-800 text-zinc-400 hover:border-zinc-700 hover:text-zinc-200'
            }`}
          >
            <div className="flex items-center gap-2 mb-1.5">
              <Icon className={`w-4 h-4 ${active ? 'text-emerald-400' : 'text-zinc-500'}`} />
              <span className="font-medium text-sm">{option.title}</span>
            </div>
            <p className="text-xs text-zinc-400 leading-relaxed">{option.description}</p>
          </button>
        );
      })}
    </div>
  );
}