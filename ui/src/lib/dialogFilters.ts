/**
 * File dialog filters including both lowercase and uppercase extensions so GTK's
 * case-sensitive Linux file chooser shows `.FLAC`, `.SET`, and `.MIX` files too.
 */
export const FLAC_FILTER = {
  name: 'Audio Files (FLAC, WAV, MP3, M4A, OGG, AIFF)',
  extensions: [
    'flac', 'FLAC',
    'wav', 'WAV', 'wave', 'WAVE',
    'mp3', 'MP3',
    'm4a', 'M4A', 'aac', 'AAC', 'alac', 'ALAC',
    'ogg', 'OGG', 'oga', 'OGA',
    'aiff', 'AIFF', 'aif', 'AIF', 'aifc', 'AIFC',
    'caf', 'CAF', 'mka', 'MKA', 'webm', 'WEBM',
  ],
};
export const SETLIST_FILTER = { name: 'Setlist', extensions: ['set', 'SET'] };
export const CHAIN_FILTER = { name: 'Set Chain', extensions: ['chain', 'CHAIN'] };
export const SETLIST_OR_CHAIN_FILTER = { name: 'Setlist or Set Chain', extensions: ['set', 'SET', 'chain', 'CHAIN'] };
export const MIX_FILTER = { name: 'Mix Script (v1)', extensions: ['mix', 'MIX'] };
export const SETLIST_BUNDLE_FILTER = { name: 'Setlist Bundle (.djmix.zip)', extensions: ['zip', 'ZIP'] };
export const LOG_FILE_FILTER = { name: 'Diagnostic Log (.log)', extensions: ['log', 'txt'] };
export const FEEDBACK_FILE_FILTER = { name: 'Feedback (.md)', extensions: ['md', 'txt'] };
