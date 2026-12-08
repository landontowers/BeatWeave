/** Bytes per bucket in `PeakTexels` (see `ipc/types.ts`), and where each value sits. */
export const PEAK_TEXEL = { size: 4, low: 0, midHigh: 1, envelope: 2, rms: 3 } as const;

/** How many buckets `texels` holds. */
export function peakCount(texels: Uint8Array): number {
  return Math.floor(texels.length / PEAK_TEXEL.size);
}

/** A `PeakTexels` value of bucket `i` (`field` from {@link PEAK_TEXEL}), back over `[0, 2]`. */
export function peakValue(texels: Uint8Array, i: number, field: number): number {
  return (texels[i * PEAK_TEXEL.size + field] / 255) * 2;
}
