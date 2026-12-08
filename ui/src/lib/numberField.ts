/**
 * Parses a numeric form input, returning `null` for blank, whitespace, or non-finite values
 * so callers can restore the previous value instead of committing `Number('') === 0`.
 */
export function parseNumberField(raw: string): number | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const parsed = Number(trimmed);
  return Number.isFinite(parsed) ? parsed : null;
}
