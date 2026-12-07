/** Platform UI helpers evaluated once from the host environment. */
function detectIsMac(): boolean {
  if (typeof navigator === 'undefined') return false;
  const nav = navigator as Navigator & { userAgentData?: { platform?: string } };
  const raw = nav.userAgentData?.platform || nav.platform || nav.userAgent || '';
  return /mac|iphone|ipad/i.test(raw);
}

export const isMac = detectIsMac();
export const modKey = isMac ? '⌘' : 'Ctrl+';
export const modKeyName = isMac ? '⌘' : 'Ctrl';
export const revealLabel = isMac ? 'Show in Finder' : 'Show in folder';
