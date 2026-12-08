import type { LibraryEntry, TrackAsset } from '../ipc/types';

export interface TrackNameParts {
  songName: string;
  artistName: string | null;
  stemLabel: string | null;
  matchedLibraryEntry: LibraryEntry | null;
}

export interface DeckClipLabelParts {
  displayName: string;
  bpmLabel: string | null;
  keyLabel: string | null;
  prefixText: string;
  fullText: string;
}

const STEM_LABELS: Record<string, string> = {
  vocals: 'Vocals',
  drums: 'Drums',
  bass: 'Bass',
  other: 'Other',
};

/** Normalizes file paths across slashes for library/stem matching. */
function normPath(path: string | null | undefined): string {
  return (path ?? '').replaceAll('\\', '/');
}

/** Extracts filename stem and optional `"Artist - Title"` / stem kind from a file path. */
export function parseTrackPath(path: string | null | undefined): {
  title: string | null;
  artist: string | null;
  stemLabel: string | null;
} {
  if (!path) {
    return { title: null, artist: null, stemLabel: null };
  }
  const clean = path.replaceAll('\\', '/').split('/').pop() ?? '';
  const stem = clean.replace(/\.[^.]+$/, '').trim();
  if (!stem) {
    return { title: null, artist: null, stemLabel: null };
  }
  const stemLabel = STEM_LABELS[stem.toLowerCase()] ?? null;
  if (stemLabel) {
    return { title: null, artist: null, stemLabel };
  }
  const sep = stem.indexOf(' - ');
  if (sep > 0) {
    const artist = stem.slice(0, sep).trim();
    const title = stem.slice(sep + 3).trim();
    if (artist && title) {
      return { title, artist, stemLabel: null };
    }
  }
  return { title: stem, artist: null, stemLabel: null };
}

/** Converts a sanitized DSL `track_id` fallback into a readable title when metadata is absent. */
function humanizeTrackId(trackId: string, stemLabel: string | null): string {
  let raw = trackId.trim();
  if (stemLabel) {
    const suffix = `_${stemLabel.toLowerCase()}`;
    if (raw.toLowerCase().endsWith(suffix)) {
      raw = raw.slice(0, -suffix.length);
    }
  }
  return raw.replace(/_+/g, ' ').trim() || trackId;
}

export type LibraryPathIndex = Map<string, { entry: LibraryEntry; stemLabel: string | null }>;

/** Builds an O(1) lookup map from normalized song and stem file paths to their library entry. */
export function buildLibraryPathIndex(libraryTracks: readonly LibraryEntry[] | undefined): LibraryPathIndex {
  const index: LibraryPathIndex = new Map();
  if (!libraryTracks?.length) return index;
  for (const entry of libraryTracks) {
    const mainNorm = normPath(entry.path);
    if (mainNorm && !index.has(mainNorm)) {
      index.set(mainNorm, { entry, stemLabel: null });
    }
    if (entry.stem_files) {
      for (const [kind, stemPath] of Object.entries(entry.stem_files)) {
        const stemNorm = normPath(stemPath);
        if (stemNorm && !index.has(stemNorm)) {
          index.set(stemNorm, { entry, stemLabel: STEM_LABELS[kind.toLowerCase()] ?? null });
        }
      }
    }
  }
  return index;
}

/** Resolves clean `<song_name>`, `<artist_name>`, and optional stem label for a track or stem asset. */
export function resolveTrackNameParts(opts: {
  trackId: string;
  asset?: TrackAsset | null;
  libraryTracks?: LibraryEntry[];
  libraryIndex?: LibraryPathIndex;
}): TrackNameParts {
  const { trackId, asset, libraryTracks, libraryIndex } = opts;
  const assetNorm = normPath(asset?.path);
  let matchedLibraryEntry: LibraryEntry | null = null;
  let stemLabel = parseTrackPath(asset?.path).stemLabel;

  if (assetNorm && libraryIndex) {
    const hit = libraryIndex.get(assetNorm);
    if (hit) {
      matchedLibraryEntry = hit.entry;
      stemLabel = stemLabel ?? hit.stemLabel;
    }
  } else if (assetNorm && libraryTracks?.length) {
    for (const entry of libraryTracks) {
      if (normPath(entry.path) === assetNorm) {
        matchedLibraryEntry = entry;
        break;
      }
      if (entry.stem_files) {
        for (const [kind, stemPath] of Object.entries(entry.stem_files)) {
          if (stemPath && normPath(stemPath) === assetNorm) {
            matchedLibraryEntry = entry;
            stemLabel = stemLabel ?? STEM_LABELS[kind.toLowerCase()] ?? null;
            break;
          }
        }
        if (matchedLibraryEntry) break;
      }
    }
  }

  const parsed = parseTrackPath(asset?.path);
  const rawAssetTitle = asset?.title?.trim() || null;
  const isBareStemTitle =
    rawAssetTitle !== null && STEM_LABELS[rawAssetTitle.toLowerCase()] !== undefined;

  let songName =
    (!isBareStemTitle ? rawAssetTitle : null) ||
    matchedLibraryEntry?.title?.trim() ||
    parsed.title ||
    humanizeTrackId(trackId, stemLabel);

  if (stemLabel && !songName.toLowerCase().endsWith(`(${stemLabel.toLowerCase()})`)) {
    songName = `${songName} (${stemLabel})`;
  }

  const artistName =
    asset?.artist?.trim() || matchedLibraryEntry?.artist?.trim() || parsed.artist || null;

  return { songName, artistName, stemLabel, matchedLibraryEntry };
}

/** Formats `<song_name> - <artist_name>` (or `<song_name>` if artist is absent). */
export function formatTrackDisplayName(opts: {
  trackId: string;
  asset?: TrackAsset | null;
  libraryTracks?: LibraryEntry[];
}): string {
  const { songName, artistName } = resolveTrackNameParts(opts);
  return artistName ? `${songName} - ${artistName}` : songName;
}

/** Formats deck clip labels as `<song_name> - <artist_name> - <bpm> - <key>`. */
export function formatDeckClipLabel(opts: {
  trackId: string;
  asset?: TrackAsset | null;
  mixBpm?: number | null;
  libraryTracks?: LibraryEntry[];
  libraryIndex?: LibraryPathIndex;
}): DeckClipLabelParts {
  const parts = resolveTrackNameParts(opts);
  const displayName = parts.artistName
    ? `${parts.songName} - ${parts.artistName}`
    : parts.songName;

  const fileBpm = opts.asset?.beatgrid?.bpm ?? parts.matchedLibraryEntry?.bpm ?? null;
  const activeBpm =
    opts.mixBpm && opts.mixBpm > 0 ? opts.mixBpm : fileBpm && fileBpm > 0 ? fileBpm : null;

  let bpmLabel: string | null = null;
  if (activeBpm !== null) {
    if (fileBpm && fileBpm > 0) {
      const pct = ((activeBpm - fileBpm) / fileBpm) * 100;
      bpmLabel =
        Math.abs(pct) >= 0.1
          ? `${fileBpm.toFixed(1)} → ${activeBpm.toFixed(1)} BPM (${pct > 0 ? '+' : ''}${pct.toFixed(1)}%)`
          : `${activeBpm.toFixed(1)} BPM`;
    } else {
      bpmLabel = `${activeBpm.toFixed(1)} BPM`;
    }
  }

  const rawKey = opts.asset?.beatgrid?.key ?? parts.matchedLibraryEntry?.key ?? null;
  const keyLabel = rawKey?.trim() ? rawKey.trim() : null;

  const prefixText = bpmLabel ? `${displayName} - ${bpmLabel}` : displayName;
  const fullText = keyLabel ? `${prefixText} - ${keyLabel}` : prefixText;

  return { displayName, bpmLabel, keyLabel, prefixText, fullText };
}
