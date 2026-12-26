function sanitizeSegment(text: string): string {
  return text
    .trim()
    .replace(/[<>:"/\\|?*]/g, '')
    .replace(/\s+/g, '');
}

export function buildFileName(
  year: number,
  clientOrEvent: string,
  sessionName: string,
  sequenceNumber: number,
  extension: string
): string {
  const cleanClient = sanitizeSegment(clientOrEvent) || 'Cliente';
  const cleanSession = sanitizeSegment(sessionName) || 'Sesion';
  const seq = String(sequenceNumber).padStart(4, '0');
  const cleanExt = extension.replace(/^\./, '').toLowerCase();

  return `${year} - ${cleanClient} - ${cleanSession} - ${seq}.${cleanExt}`;
}