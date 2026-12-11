// Tutorial cards for the Console Dock beside the timeline: its library tab, the Selected Clip
// inspector, Master Tempo, and the Automation (effects) matrix.

import type { GlossaryKey } from '../glossary.ts';
import type { Term, Tutorial } from '../types.ts';
import { modKey, modKeyName } from '../../lib/platform.ts';

/** Terms only this screen's cards use (shared terms live in glossary.ts). */
export const consoleTerms = {
  pitch: { term: 'Pitch', def: 'How high or low a sound is.' },
  lufs: { term: 'LUFS', def: 'A measure of how loud a song sounds on average.' },
  solo: { term: 'Solo', def: 'Hear only this part, with every other part silenced.' },
  pan: { term: 'Pan', def: 'Where a sound sits between the left and right speakers.' },
  semitone: { term: 'Semitone', def: 'One step up or down on a piano keyboard.' },
  resonance: { term: 'Resonance (Q)', def: 'A sharp, ringing peak right where the sound starts being cut.' },
  reverb: { term: 'Reverb', def: 'The echo of a room or hall, added to a sound.' },
} satisfies Record<string, Term>;

export const consoleTutorials = {
  // ---- The dock itself
  'console.dock': {
    title: 'Console Dock',
    what: 'Holds the library, the selected song’s settings, the mix tempo and effects.',
    how: 'Switch with the Inspector and Library tabs on top. Press `B` to hide or show it.',
  },
  'console.tab-inspector': {
    title: 'Inspector',
    what: 'Shows the selected song, the mix tempo and the effect controls.',
    how: 'Click the tab, then click a song on the timeline to inspect it.',
  },
  'console.tab-library': {
    title: 'Library tab',
    what: 'Shows your songs. The number is how many the library holds.',
    how: 'Click the tab. A dot means some songs are still being analysed.',
    terms: ['library', 'analysis'],
  },
  'console.collapse': {
    title: 'Collapse dock',
    what: 'Shrinks the dock to a thin strip, giving the timeline more room.',
    how: 'Click «, or press `B`. Click » or press `B` again to bring it back.',
  },
  'console.rail': {
    title: 'Dock shortcuts',
    what: 'Opens the dock again, at the library or the inspector.',
    how: 'Click Lib for the library. Clip, BPM and FX open the inspector.',
  },

  // ---- Library tab
  'console.library': {
    title: 'Track Library',
    what: 'Lists your songs, ready to add to the timeline.',
    how: 'Drag a song onto the timeline, or click its add button on the right.',
    terms: ['library'],
  },
  'console.import-files': {
    title: '+ Files',
    what: 'Adds FLAC files to the library, inside the selected folder if one is.',
    how: 'Click, then pick one or more files. Songs already in the library are skipped.',
    terms: ['flac', 'folder'],
  },
  'console.import-folder': {
    title: '+ Folder',
    what: 'Adds every FLAC in a folder on your disk, subfolders included.',
    how: 'Click, then pick a folder. It becomes a library folder with the same name.',
    terms: ['flac', 'folder'],
  },
  'console.analysis-progress': {
    title: 'Analysis progress',
    what: 'Shows the app measuring new songs in the background.',
    how: 'Keep working while it runs. Results are saved, so each song is analysed once.',
    terms: ['analysis', 'cache'],
  },
  'console.stem-progress': {
    title: 'Stem splitting progress',
    what: 'Shows songs being split into stems in the background.',
    how: 'Keep working while it runs. A song’s Stems button appears when it is done.',
    terms: ['stems'],
  },
  'console.library-pick': {
    title: 'Pick a song',
    what: 'Waits for you to choose the song to insert or swap in.',
    how: [
      'Click Insert or Swap on a song below',
      'Insert moves later songs back; Swap drops the old effects',
      'Click Cancel or press `Esc` to stop',
    ],
    terms: ['effect'],
  },
  'console.target-deck': {
    title: 'Target Deck',
    what: 'Chooses which deck the add buttons put songs on.',
    how: 'Click a deck letter. Each song’s button then reads +A, +B and so on.',
    terms: ['deck'],
  },
  'console.library-filter': {
    title: 'Filter',
    what: 'Narrows the list to songs matching a title, artist, BPM or key.',
    how: 'Type part of a name, a tempo like 128, or a key. Clear it to see every song.',
    terms: ['bpm', 'key'],
  },
  'console.library-sort': {
    title: 'Sort',
    what: 'Orders the list by title, by tempo or by key.',
    how: 'Click A-Z, BPM or Key. Songs close in tempo or key usually blend best.',
    terms: ['bpm', 'key'],
  },
  'console.library-song': {
    title: 'Library song',
    what: 'Shows a song’s tempo, key and length once it is analysed.',
    how: 'Drag it onto the timeline, or click its add button on the right.',
    terms: ['bpm', 'key'],
  },
  'console.library-add': {
    title: 'Add to deck',
    what: 'Adds the song to the target deck, at the playhead or after its last song.',
    how: 'Click +A or +B. After Insert song after… or Replace with…, it reads Insert or Swap.',
    terms: ['deck', 'playhead'],
  },
  'console.library-remove': {
    title: 'Remove from library',
    what: 'Takes the song out of the library, its folder and every crate.',
    how: 'Click ×. The audio file stays on your disk.',
    terms: ['library', 'crate'],
  },
  'console.analysis-failed': {
    title: 'Failed',
    what: 'Means the app could not read or measure this song.',
    how: 'Hover the badge to see why. The file may be damaged or not a real FLAC.',
    terms: ['analysis'],
  },
  'console.song-stems': {
    title: 'Stems',
    what: 'Shows this song’s separate vocals, drums, bass and other parts.',
    how: 'Click Stems ▸, then drag a part onto the timeline or click its add button.',
    terms: ['stems'],
    diagram: 'stems',
  },
  'console.split-stems': {
    title: 'Split Stems',
    what: 'Separates a song into vocals, drums, bass and other parts.',
    how: 'Click once. It runs in the background; a Retry button appears if it fails.',
    terms: ['stems'],
    diagram: 'stems',
  },
  'console.stem-chip': {
    title: 'Stem file',
    what: 'Holds one part of the song, such as just the vocals.',
    how: 'Drag it onto the timeline, or click its add button for the target deck. It keeps the song’s beats.',
    terms: ['stems', 'beatgrid'],
  },

  // ---- Inspector: Selected Clip
  'console.clip': {
    title: 'Selected Clip',
    what: 'Shows the settings of the song selected on the timeline.',
    how: `Click a song to select it. \`${modKeyName}\`+click adds more; \`${modKey}A\` selects all.`,
  },
  'console.select-all': {
    title: 'All',
    what: 'Selects every song on the timeline.',
    how: `Click, or press \`${modKey}A\`. Drag any selected song to move them all together.`,
  },
  'console.multi-select': {
    title: 'Songs selected',
    what: 'Shows how many songs are selected together.',
    how: `Drag any of them to move all in step. \`${modKeyName}\`+click a song to add or drop it.`,
  },
  'console.clear-selection': {
    title: 'Clear',
    what: 'Deselects every selected song.',
    how: 'Click, or press `Esc`.',
  },
  'console.remove-clip': {
    title: 'Delete from timeline',
    what: 'Takes the selected songs off the timeline. They stay in the library.',
    how: 'Click Del, or press `Delete`. Undo puts them back.',
  },
  'console.loudness': {
    title: 'LUFS',
    what: 'Shows how loud the song is on average.',
    how: 'Compare songs: a lower number is quieter. Lower a loud song’s fader to even them out.',
    terms: ['lufs', 'fader'],
  },
  'console.key': {
    title: 'Key',
    what: 'Shows the musical key the app detected for this song.',
    how: 'Put songs in the same or a close key next to each other for smooth blends.',
    terms: ['key'],
  },
  'console.clip-deck': {
    title: 'Deck',
    what: 'Moves the song to another deck, keeping its place in time.',
    how: 'Click a deck letter.',
    terms: ['deck'],
  },
  'console.play-bpm': {
    title: 'Play BPM',
    what: 'Sets the tempo this song plays at in the mix.',
    how: 'Type a BPM or click −1 and +1. The badge says Master, Override or Locked.',
    terms: ['bpm', 'time-stretch', 'master-bpm'],
    diagram: 'tempo-ramp',
  },
  'console.native': {
    title: 'Native',
    what: 'Plays the song at its own recorded tempo, with no stretching.',
    how: 'Click. It shows only while the song is sped up or slowed down.',
    terms: ['time-stretch'],
  },
  'console.follow-master': {
    title: 'Master',
    what: 'Drops this song’s own tempo, so it follows the Master BPM again.',
    how: 'Click. It shows only while the song has its own Play BPM.',
    terms: ['master-bpm'],
  },
  'console.file-bpm': {
    title: 'File BPM',
    what: 'Holds the tempo the song was recorded at, as analysis detected it.',
    how: 'Fix it only if detection is wrong; use Play BPM to change speed. The badge shows the stretch.',
    terms: ['beatgrid', 'analysis', 'time-stretch'],
    diagram: 'beatgrid',
  },
  'console.bpm-halve-double': {
    title: '×½ and ×2',
    what: 'Fixes a tempo detected at half or double the real speed.',
    how: 'Click ×½ if the BPM is twice what you hear, ×2 if it is half.',
    terms: ['bpm', 'beatgrid'],
    diagram: 'beatgrid',
  },
  'console.bpm-auto': {
    title: 'Auto',
    what: 'Restores the File BPM that analysis detected.',
    how: 'Click to undo your own File BPM changes.',
    terms: ['analysis'],
  },
  'console.stretch': {
    title: 'Stretch',
    what: 'Chooses what happens to pitch when the song plays faster or slower.',
    how: 'KeyLock keeps the pitch the same. Vinyl lets pitch rise and fall with speed, like a record.',
    terms: ['time-stretch', 'pitch'],
  },
  'console.split': {
    title: 'Split',
    what: 'Cuts the selected song in two at the playhead.',
    how: 'Select one song, put the playhead inside it, then click Split.',
    terms: ['playhead'],
  },
  'console.loop-region': {
    title: 'Loop Region',
    what: 'Turns on the tool for marking part of a song to repeat.',
    how: 'Click, then drag across a song’s waveform. Click again or press `Esc` to leave it.',
  },
  'console.loop-repeat': {
    title: 'Cut and repeat',
    what: 'Repeats the marked part of the song several times in a row.',
    how: [
      'Drag across the waveform to mark a part',
      'Pick ×2, ×4, ×8 or type a count',
      'Click Apply',
      'In a setlist’s track editor, mark a part between the transitions: everything after it moves later, and the loop is saved with the track',
    ],
    terms: ['beat'],
  },
  'console.stems': {
    title: 'Stems',
    what: 'Splits the song into parts you can mute, solo or fade one by one.',
    how: 'Click Split Stems once. When they are ready, use the M and S buttons below.',
    terms: ['stems', 'solo'],
    diagram: 'stems',
  },
  'console.extract-stems': {
    title: 'Extract → A–D',
    what: 'Replaces the song with its four stems, one on each deck A to D.',
    how: 'Click. The stems stay lined up, so it sounds the same until you change one.',
    terms: ['stems', 'deck'],
  },
  'console.stem-lane': {
    title: 'Stem volume curve',
    what: 'Picks this stem’s volume effect, to draw how loud it is over time.',
    how: 'Click the stem name, then draw points on the timeline. Click it again to stop.',
    terms: ['keyframe', 'ramp'],
    diagram: 'ramp',
  },
  'console.stem-mute': {
    title: 'Mute (M)',
    what: 'Silences this stem for the whole song.',
    how: 'Click M to mute or unmute. An effect on one stem mutes the others by itself.',
    terms: ['stems', 'effect'],
  },
  'console.stem-solo': {
    title: 'Solo (S)',
    what: 'Plays only this stem and mutes the other three.',
    how: 'Click S. Click it again to hear every stem.',
    terms: ['solo', 'stems'],
  },

  // ---- Inspector: Master Tempo
  'console.master-tempo': {
    title: 'Master Tempo',
    what: 'Sets the tempo the whole mix plays at.',
    how: 'Set a Default BPM, then choose Auto Transitions or Lock All below it.',
    terms: ['master-bpm', 'bpm'],
  },
  'console.master-bpm': {
    title: 'Default BPM',
    what: 'Sets the tempo for every song that has no Play BPM of its own.',
    how: 'Type a BPM and press `Enter`, or click −1 and +1.',
    terms: ['master-bpm', 'time-stretch'],
  },
  'console.tempo-auto': {
    title: 'Auto Transitions',
    what: 'Lets songs keep their own Play BPM, gliding between tempos at each transition.',
    how: 'Click. Songs without their own Play BPM use the Default BPM.',
    terms: ['master-bpm', 'transition'],
    diagram: 'tempo-ramp',
  },
  'console.tempo-lock': {
    title: 'Lock All',
    what: 'Plays the whole mix at the Default BPM, ignoring each song’s Play BPM.',
    how: 'Click. Switch back to Auto Transitions to give songs their own tempo again.',
    terms: ['master-bpm', 'time-stretch'],
  },

  // ---- Inspector: Automation
  'console.automation': {
    title: 'Automation',
    what: 'Changes a song’s sound over time with effects drawn on the timeline.',
    how: ['Pick an effect below', 'Click a song’s lane where the ramp starts, then where it ends', 'Click a point to edit it here'],
    terms: ['effect', 'keyframe', 'ramp'],
    diagram: 'ramp',
  },
  'console.all-active': {
    title: 'All Active',
    what: 'Shows every effect curve at once, with clicks selecting songs again.',
    how: 'Click. The number counts the effects that have points in the mix.',
    terms: ['effect', 'keyframe'],
  },
  'console.fx-box': {
    title: 'Effect Controls',
    what: 'Shows the extra settings of the effect you picked below.',
    how: 'Pick an effect to fill it. `Shift`+drag across the lanes to clear effects in that window.',
    terms: ['effect'],
  },
  'console.fx-setting': {
    title: 'Effect setting',
    what: 'Sets how the picked effect sounds, everywhere in the mix.',
    how: 'Drag the slider or click a preset. 1/4 means a quarter of a beat.',
    terms: ['beat'],
  },
  'console.keyshift-amount': {
    title: 'Keyshift amount',
    what: 'How many semitones the buttons below shift a song.',
    how: 'Click a preset, use − and +, or type a number from -12 to 12.',
    terms: ['semitone'],
  },
  'console.keyshift-apply': {
    title: 'Apply a keyshift',
    what: 'Puts the amount on the selected song.',
    how: 'Whole song shifts all of it. At playhead adds a point there. Reset removes its keyshift.',
  },
  'console.keyshift-snap': {
    title: 'Keyshift snap',
    what: 'What the points you draw or drag land on.',
    how: 'Semitone for key changes, ½ step for half steps, Fine to tune by the cent.',
    terms: ['semitone'],
  },
  'console.keyshift-motion': {
    title: 'Glide or jump',
    what: 'How pitch moves from one keyshift point to the next.',
    how: 'Glide slides there. Jump holds the key, then changes at the next point. Sets the selected song and what you draw.',
  },
  'console.fx-deselect': {
    title: 'Deselect effect',
    what: 'Unpicks the effect, so clicks select and move songs again.',
    how: 'Click ×, or press `Esc`. Its curves stay as they are.',
  },
  'console.fx-clear': {
    title: 'Clear FX',
    what: 'Removes one effect from the selected song only.',
    how: 'Choose the effect in the menu, then click Clear FX. With an effect picked, the button clears that one.',
    terms: ['effect'],
  },
  'console.fx-clear-all': {
    title: 'Clear All',
    what: 'Removes every effect from the selected song.',
    how: 'Click. Other songs keep theirs, and Undo puts them back.',
    terms: ['effect'],
  },
  'console.fx-core': {
    title: 'Core',
    what: 'Changes a song’s volume, left-right position or pitch over time.',
    how: 'Pick Fader, Pan or Keyshift, then draw its curve on the song.',
    terms: ['fader', 'pan', 'semitone'],
  },
  'console.fx-stems': {
    title: 'Stems',
    what: 'Fades the vocals, drums, bass or other part of a song on its own.',
    how: 'Split the song’s stems first, then pick one and draw its curve.',
    terms: ['stems'],
    diagram: 'stems',
  },
  'console.fx-eq': {
    title: '3-Band EQ',
    what: 'Turns a song’s bass, middle or treble up or down over time.',
    how: 'Pick EQ Low, Mid or High. Cut one song’s bass as the next comes in, so basses never clash.',
    terms: ['eq'],
  },
  'console.fx-filter': {
    title: 'Filter',
    what: 'Sweeps away a song’s highs or lows, for smooth or dramatic changes.',
    how: 'Pick Low Pass or High Pass and draw a sweep. Cutoff, Reso Q and Color shape it.',
    terms: ['filter', 'resonance'],
  },
  'console.fx-sends': {
    title: 'FX & Sends',
    what: 'Adds sound effects such as echo, reverb, gate and riser over time.',
    how: 'Pick one, draw its amount on the song, then adjust it in Effect Controls.',
    terms: ['effect', 'reverb'],
  },
  'console.effect-info': {
    title: 'Picked effect',
    what: 'Shows the picked effect’s range and its value when it does nothing.',
    how: 'Click a song’s lane where the ramp starts, then where it ends.',
    terms: ['ramp'],
  },
  'console.keyframe': {
    title: 'Selected point',
    what: 'Shows the effect point you clicked: its value and the beat it sits on.',
    how: 'Type a beat after @ to move it, or click Delete Pt to remove it.',
    terms: ['keyframe', 'beat'],
  },
} satisfies Record<string, Tutorial<GlossaryKey>>;
