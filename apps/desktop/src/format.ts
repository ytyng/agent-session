export function count(number: number, noun: string): string {
  return `${number} ${noun}${number === 1 ? '' : 's'}`;
}

export function when(ms: number): string {
  const minutes = Math.max(0, Math.floor((Date.now() - ms) / 60000));
  if (minutes < 60) return `${minutes} min ago`;
  if (minutes < 2880) return `${count(Math.floor(minutes / 60), 'hour')} ago`;
  return `${Math.floor(minutes / 1440)} days ago`;
}

export function exact(ms: number): string {
  return new Date(ms).toLocaleString();
}
