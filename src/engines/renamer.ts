function sanitizeSegment(text: string): string {
  return text
    .trim()
    .replace(/[<>:"/\\|?*]/g, '')
    .replace(/\s+/g, '');
}

export function getCurrentYear(): number {
  return new Date().getFullYear();
}

export function buildFileName(
  year: number | undefined | null,
  clientOrEvent: string,
  sessionName: string,
  sequenceNumber: number,
  extension: string
): string {
  const resolvedYear =
    typeof year === 'number' && !Number.isNaN(year) && year > 1900
      ? year
      : getCurrentYear();

  const cleanClient = sanitizeSegment(clientOrEvent) || 'Cliente';
  const cleanSession = sanitizeSegment(sessionName) || 'Sesion';
  const seq = String(sequenceNumber).padStart(4, '0');
  const cleanExt = extension.replace(/^\./, '').toLowerCase();

  return `${resolvedYear} - ${cleanClient} - ${cleanSession} - ${seq}.${cleanExt}`;
}