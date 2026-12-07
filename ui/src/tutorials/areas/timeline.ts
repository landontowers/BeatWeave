// Tutorial cards for the Timeline screen: the top bar while the timeline shows, the ruler and
// tempo line, the deck lanes and what is drawn on them, the deck headers, the song menu, and the
// overview bar under the lanes.

import type { GlossaryKey } from '../glossary.ts';
import type { Term, Tutorial } from '../types.ts';

/** Terms only this screen's cards use (shared terms live in glossary.ts). */
export const timelineTerms = {
  metronome: { term: 'Metronome', def: 'A steady tick on every beat, to check timing by ear.' },
  'in-out-range': { term: 'In–Out range', def: 'A stretch of the mix you mark, to loop it or export it alone.' },
  'sample-rate': { term: 'Sample rate', def: 'How many times a second the sound is measured. 44.1 kHz is CD quality.' },
  'true-peak': { term: 'True peak', def: 'The loudest instant of the sound. A ceiling keeps it from crackling.' },
  bundle: { term: 'Bundle', def: 'A folder holding the exported audio file and its track lists.' },
  trim: { term: 'Trim', def: 'Cutting off the start or end of a song. The file itself is untouched.' },
  's-curve': { term: 'S-curve', def: 'A change that starts slowly, speeds up, then slows down again.' },
} satisfies Record<string, Term>;

export const timelineTutorials = {
  // ---- Top bar: file and history
  'timeline.new': {
    title: 'New',
    what: 'Starts an empty .mix file to arrange songs on the timeline.',
    how: 'Click or press `Ctrl+N`, then choose where to save it.',
    terms: ['mix-file'],
  },
  'timeline.open': {
    title: 'Open',
    what: 'Opens a .mix file you saved before.',
    how: 'Click or press `Ctrl+O`, then pick the file.',
    terms: ['mix-file'],
  },
  'timeline.project': {
    title: 'Project file',
    what: 'Shows the name of the .mix file you are working on.',
    how: 'Your timeline edits are saved into this file. Use New or Open to switch files.',
    terms: ['mix-file'],
  },
  'timeline.history': {
    title: 'Undo and Redo',
    what: 'Steps back or forward through your changes to the mix.',
    how: 'Click, or press `Ctrl+Z` to undo and `Ctrl+Shift+Z` to redo.',
  },

  // ---- Top bar: transport and position
  'timeline.skip-ends': {
    title: 'Mix start and end',
    what: 'Jumps the playhead to the very start or the very end of the mix.',
    how: 'Click, or press `Home` for the start and `End` for the end.',
    terms: ['playhead'],
  },
  'timeline.skip-song': {
    title: 'Previous and next song',
    what: 'Jumps the playhead to the nearest place where a song starts or ends.',
    how: 'Click, or press `[` to go back and `]` to go forward.',
    terms: ['playhead'],
  },
  'timeline.play': {
    title: 'Play / Pause',
    what: 'Plays the mix from the playhead, or pauses it.',
    how: 'Click or press `Space`. With Loop on, playback repeats.',
    terms: ['playhead'],
  },
  'timeline.stop': {
    title: 'Stop',
    what: 'Stops playback. The playhead stays where it stopped.',
    how: 'Click or press `Shift+Space`. Play starts again from the playhead.',
  },
  'timeline.position': {
    title: 'Position',
    what: 'Shows where the playhead is, in minutes and seconds and in bars.',
    how: 'Read it while you play or edit. Bar 3.2 means beat 2 of bar 3.',
    terms: ['bar', 'beat'],
  },
  'timeline.master-bpm': {
    title: 'Master BPM',
    what: 'Sets the tempo songs play at, unless a song sets its own.',
    how: 'Type a BPM and press `Enter`, or click − and +. Hold `Shift` to step by 0.5.',
    terms: ['master-bpm', 'bpm', 'time-stretch'],
  },
  'timeline.live-bpm': {
    title: 'Tempo now',
    what: 'Shows the tempo at the playhead when it differs from the master BPM.',
    how: 'Watch it during a transition. An arrow means the tempo is rising or falling here.',
    terms: ['master-bpm'],
    diagram: 'tempo-ramp',
  },

  // ---- Top bar: session switches
  'timeline.click': {
    title: 'Click',
    what: 'Plays a metronome tick on the beat along with the mix.',
    how: 'Click to turn it on or off. Use it to hear whether songs sit on the beat.',
    terms: ['metronome', 'beat'],
  },
  'timeline.loop': {
    title: 'Loop',
    what: 'Repeats the In–Out range while playing, or the whole mix if none is set.',
    how: 'Click or press `L`. Mark a range by dragging along the ruler, or with `I` and `O`.',
    terms: ['in-out-range'],
  },
  'timeline.follow': {
    title: 'Follow',
    what: 'Scrolls the timeline so the playhead stays in view while playing.',
    how: 'Click or press `F`. Scrolling the timeline yourself turns it off.',
    terms: ['playhead'],
  },
  'timeline.ripple': {
    title: 'Ripple',
    what: 'Moves every later song along with the song you drag.',
    how: 'Click to keep it on, or hold `Ctrl` while dragging. A library song dropped on a song goes in after it.',
    diagram: 'ripple',
  },

  // ---- Top bar: settings popover
  'timeline.settings': {
    title: 'Project settings',
    what: 'Shows the sample rate, loudness and peak limit the mix renders with.',
    how: 'Click the gear to see them. They are set in the .mix file: change them there in a text editor.',
    terms: ['sample-rate', 'lufs', 'true-peak'],
  },
  'timeline.clear-range': {
    title: 'Clear In–Out Range',
    what: 'Removes the In–Out range marked on the ruler.',
    how: 'Click. Double-clicking the ruler does the same.',
    terms: ['in-out-range'],
  },
  'timeline.clear-cache': {
    title: 'Clear Track Analysis Cache',
    what: 'Deletes saved song analysis, so each song is measured again.',
    how: 'Click if tempos or beats look wrong. Songs take longer to open the next time.',
    terms: ['cache', 'analysis'],
  },

  // ---- Top bar: export popover
  'timeline.export': {
    title: 'Export…',
    what: 'Renders the mix, or part of it, to one 24-bit FLAC file.',
    how: ['Click Export… or press `Ctrl+E`', 'Choose a name and what to export', 'Click Start Export'],
    terms: ['flac'],
  },
  'timeline.export-name': {
    title: 'Bundle',
    what: 'Names the export folder and the audio file inside it.',
    how: 'Type a name. The folder goes in exports, beside your .mix file.',
    terms: ['bundle'],
  },
  'timeline.export-scope': {
    title: 'Full Mix or In–Out',
    what: 'Chooses whether to export the whole mix or only the In–Out range.',
    how: 'Click one. Mark a range first with `I` and `O`, or by dragging along the ruler.',
    terms: ['in-out-range'],
  },
  'timeline.export-cue': {
    title: 'CUE sheet and tracklist',
    what: 'Also writes a CUE sheet and a tracklist beside the audio file.',
    how: 'Leave it ticked to get both, or untick it for the audio file only.',
    terms: ['cue-sheet'],
  },
  'timeline.export-start': {
    title: 'Start Export',
    what: 'Renders the audio and writes the bundle folder.',
    how: 'Click and wait. The status bar then shows where the files were saved.',
    terms: ['bundle'],
  },

  // ---- Ruler and tempo line
  'timeline.ruler': {
    title: 'Ruler',
    what: 'Counts bars and beats across the mix. Taller lines mark bars.',
    how: 'Click to move the playhead there. Drag along it to mark an In–Out range and turn Loop on.',
    terms: ['bar', 'beat', 'in-out-range'],
    diagram: 'beatgrid',
  },
  'timeline.loop-range': {
    title: 'In–Out range',
    what: 'Marks the stretch that Loop repeats and Export can render alone.',
    how: [
      'Drag an edge to resize it',
      'Drag the top band to move it; click it to toggle Loop',
      'Double-click the ruler to clear it',
    ],
    terms: ['in-out-range'],
  },
  'timeline.playhead': {
    title: 'Playhead',
    what: 'Marks the moment playing now. Play starts from here.',
    how: 'Click the ruler to move it there, or use the skip buttons in the top bar.',
    terms: ['playhead'],
  },
  'timeline.tempo-strip': {
    title: 'Tempo line',
    what: 'Draws the mix tempo over time. A slope means the tempo is changing.',
    how: 'Click to move the playhead. Auto: each song sets the tempo, gliding at transitions. Man: the master BPM.',
    terms: ['bpm', 'master-bpm'],
    diagram: 'tempo-ramp',
  },

  // ---- Deck lanes
  'timeline.clip': {
    title: 'Song',
    what: 'Plays one song on this deck. Its label shows title, artist, tempo and key.',
    how: ['Drag to move it, even to another deck', 'Right-click for split, copy and more', '`Ctrl`-click to select several'],
    terms: ['deck', 'key'],
  },
  'timeline.clip-edge': {
    title: 'Song edge',
    what: 'Sets where the song starts or stops playing.',
    how: 'Drag the edge to cut or bring back part of the song. A dashed outline shows the whole recording.',
    terms: ['trim'],
  },
  'timeline.split-seam': {
    title: 'Split point',
    what: 'Marks where a song was split into two parts.',
    how: 'Click the dashed line to join the parts back into one song.',
  },
  'timeline.overlap': {
    title: 'Transition',
    what: 'Shows where this song and one on another deck play at once.',
    how: 'Drag either song sideways to lengthen or shorten the handover, then add effects to smooth it.',
    terms: ['transition', 'overlap', 'effect'],
    diagram: 'transition-anatomy',
  },
  'timeline.clip-loop': {
    title: 'Loop region',
    what: 'Marks part of this song to repeat, chosen with the Loop Reg tool.',
    how: 'Drag its edges to resize it. Pick a repeat count and click Apply in the panel.',
  },
  'timeline.keyframe': {
    title: 'Keyframe',
    what: 'Sets an effect’s value at one moment. Lines between points are ramps.',
    how: ['Drag to change its time or value', 'Click to select it, then press `Delete`', 'Or double-click it to delete it'],
    terms: ['keyframe', 'ramp', 'effect'],
    diagram: 'ramp',
  },
  'timeline.effect-curve': {
    title: 'Ramp',
    what: 'Changes an effect smoothly from one keyframe to the next.',
    how: ['Select its effect in the panel first', 'Drag the line to bend it into an S-curve', 'Click the line to add a keyframe'],
    terms: ['ramp', 'keyframe', 's-curve'],
    diagram: 'ramp',
  },
  'timeline.effect-draw': {
    title: 'Draw effect',
    what: 'Adds the selected effect here as two keyframes joined by a ramp.',
    how: ['Click where it starts; height sets the value', 'Click again where it ends'],
    terms: ['effect', 'keyframe', 'ramp'],
    diagram: 'ramp',
  },
  'timeline.lane': {
    title: 'Empty lane',
    what: 'Holds the songs of one deck. Nothing plays on it here.',
    how: ['Drag a library song here to add it', 'Drag across songs to select them', 'Right-click to paste copied songs here'],
    terms: ['deck'],
  },

  // ---- Deck headers
  'timeline.deck': {
    title: 'Deck',
    what: 'Names this lane. The bar on the right shows its level while playing.',
    how: 'Every song in the lane plays on this deck. Drop library songs onto the lane.',
    terms: ['deck'],
  },
  'timeline.deck-remove': {
    title: 'Remove deck',
    what: 'Removes the last deck lane.',
    how: 'Click ×. Move or delete its songs first.',
    terms: ['deck'],
  },
  'timeline.solo-mute': {
    title: 'Solo and Mute',
    what: 'Hears only this deck (S), or silences it (M).',
    how: 'Click S, or press the deck’s number from `1` to `4`; `0` ends solo. Click M to mute.',
    terms: ['solo', 'deck'],
  },
  'timeline.deck-add-song': {
    title: 'Add song',
    what: 'Picks a library song to place on this deck.',
    how: 'Click +, then add a song from the Library tab that opens.',
    terms: ['library'],
  },
  'timeline.deck-resize': {
    title: 'Deck height',
    what: 'Changes the height of every deck lane at once.',
    how: 'Drag the edge up or down. Double-click it to fit all decks on screen.',
  },

  // ---- Song menu (right-click a song)
  'timeline.menu-split': {
    title: 'Split at playhead',
    what: 'Cuts the selected songs in two at the playhead.',
    how: 'Move the playhead inside a song, then click. Each effect stays with its part.',
    terms: ['playhead'],
  },
  'timeline.menu-combine': {
    title: 'Combine clips',
    what: 'Joins split parts back together, or renders several songs into one new file.',
    how: 'Select two or more songs, then click. Split parts stay editable; other songs become one audio file.',
    terms: ['rendered-file'],
  },
  'timeline.menu-clipboard': {
    title: 'Copy, Cut and Paste',
    what: 'Copies or moves songs together with their effects.',
    how: 'Click, or press `Ctrl+C`, `Ctrl+X` or `Ctrl+V`. Paste at playhead keeps their decks; Paste here puts them where you right-clicked.',
    terms: ['effect'],
  },
  'timeline.menu-insert': {
    title: 'Insert song after…',
    what: 'Adds a library song right after this one. Later songs move back.',
    how: 'Click, then pick the song in the Library tab. Nothing overlaps, and decks stay the same.',
    diagram: 'ripple',
  },
  'timeline.menu-replace': {
    title: 'Replace with…',
    what: 'Swaps this song for a library song in the same place.',
    how: 'Click, then pick the new song in the Library tab. This song’s effects are removed.',
  },
  'timeline.menu-delete': {
    title: 'Delete song',
    what: 'Removes the selected songs, and their effects, from the mix.',
    how: 'Click or press `Delete`. Undo brings them back.',
  },

  // ---- Overview bar under the lanes
  'timeline.add-deck': {
    title: '+ Add Deck',
    what: 'Adds another deck lane, up to four.',
    how: 'Click. Remove the last deck with × on its header once it is empty.',
    terms: ['deck'],
  },
  'timeline.overview': {
    title: 'Overview',
    what: 'Shows the whole mix in miniature. The box marks the part on screen.',
    how: ['Drag the box to scroll', 'Drag its edges to zoom', 'Click anywhere to jump there'],
  },
  'timeline.zoom': {
    title: 'Zoom',
    what: 'Changes how much of the mix fits on screen, counted in beats.',
    how: 'Drag the slider or click − and +. Click Fit or press `Z` to see the whole mix.',
    terms: ['beat'],
  },
} satisfies Record<string, Tutorial<GlossaryKey>>;
