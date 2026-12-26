export type WorkflowOption = 'field_backup' | 'single_card' | 'multi_card';

export interface IngestLogEntry {
  id: string;
  timestamp: string;
  client_event: string;
  source_card: string;
  phase: 'primary' | 'backup' | 'field_backup';
  photos_dest: string;
  videos_dest: string;
  photos_count: number;
  videos_count: number;
  verified_ok: boolean;
}