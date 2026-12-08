// Tutorial cards for the Setlist screen: the set, its transitions, the library beside it, the
// Now Playing card, and the bar shown while a transition is being edited.

import type { GlossaryKey } from '../glossary.ts';
import type { Tutorial } from '../types.ts';
import { modKey, revealLabel } from '../../lib/platform.ts';

export const setlistTutorials = {
  // ---- Header
  'setlist.name': {
    title: 'Setlist name',
    what: 'Names this set. Exports use it as their file name.',
    how: 'Click the name, type a new one, then press `Enter`.',
  },
  'setlist.tempo': {
    title: 'Tempo',
    what: 'Plays every song at one tempo, unless a song sets its own.',
    how: 'Type a BPM and press `Enter`. Leave it empty to play each song at its own tempo.',
    terms: ['bpm', 'time-stretch'],
  },
  'setlist.history': {
    title: 'Undo and Redo',
    what: 'Steps back or forward through your changes to this setlist.',
    how: `Click, or press \`${modKey}Z\` to undo and \`${modKey}Shift+Z\` to redo.`,
  },
  'setlist.new': {
    title: 'New',
    what: 'Starts an empty setlist, saved as a .set file.',
    how: 'Click, then choose where to save it.',
  },
  'setlist.open': {
    title: 'Open',
    what: 'Opens a setlist you saved before.',
    how: 'Click, then pick a .set file.',
  },
  'setlist.import': {
    title: 'Import…',
    what: 'Turns an older .mix file into a setlist, keeping its transitions.',
    how: 'Click, pick the .mix file, then choose where to save the new setlist.',
    terms: ['mix-file'],
  },
  'setlist.timeline': {
    title: 'Set timeline',
    what: 'Opens the whole set on the timeline, to look at it beat by beat.',
    how: `Click, or press \`${modKey}3\`. Changes made there are not kept: edit transitions with their Edit button.`,
  },
  'setlist.export': {
    title: 'Export…',
    what: 'Renders the whole set to one audio file you can share or upload.',
    how: ['Click Export…', 'Name it and click Export', `${revealLabel} opens the folder`],
    terms: ['flac', 'cue-sheet'],
  },
  'setlist.export-cue': {
    title: 'CUE sheet and tracklist',
    what: 'Also writes a tracklist and a CUE sheet beside the audio file.',
    how: 'Leave it ticked to get both. Each song is timed from where its transition starts.',
    terms: ['cue-sheet'],
  },
  'setlist.play': {
    title: 'Play set',
    what: 'Plays the set from the start, right here on the setlist.',
    how: 'Click or press `Space`. Keep editing while it plays; changes after the next song are heard.',
    terms: ['locked'],
  },
  'setlist.stop': {
    title: 'Stop',
    what: 'Stops the set and unlocks every song.',
    how: 'Click. Play set starts again from the beginning.',
  },
  'setlist.live': {
    title: 'Playing',
    what: 'Shows how far into the set you are, and what comes next.',
    how: 'Click the song name to scroll to it.',
  },
  'setlist.fold': {
    title: 'Move into transitions',
    what: 'Turns rendered files in the list into clips of the transition around them.',
    how: 'Click once. The set sounds the same; one Undo puts it back.',
    terms: ['rendered-file', 'clip'],
  },

  // ---- Songs
  'setlist.song': {
    title: 'Song',
    what: 'One song in the set, in play order.',
    how: 'Drag it to reorder. Drag songs in from the library on the right.',
  },
  'setlist.song-locked': {
    title: 'Locked song',
    what: 'This song is playing, played or up next, so it cannot change now.',
    how: 'Stop the set to edit it, or edit songs further down while it plays.',
    terms: ['locked'],
  },
  'setlist.song-art': {
    title: 'Play from here',
    what: 'Plays the set starting at this song.',
    how: 'Click the album art.',
  },
  'setlist.song-swap': {
    title: 'Swap song',
    what: 'Replaces this song with another, keeping its place in the set.',
    how: ['Click ⇄', 'Click a song in the library'],
  },
  'setlist.song-remove': {
    title: 'Remove song',
    what: 'Takes this song out of the set. Its transitions stay saved.',
    how: 'Click ×. Undo puts it back.',
  },
  'setlist.song-bpm': {
    title: 'Song tempo',
    what: 'Shows the song’s own tempo, then the tempo it plays at here.',
    how: 'Click to set its tempo for this set. Clear it to use the set’s tempo.',
    terms: ['bpm', 'time-stretch'],
    diagram: 'tempo-ramp',
  },

  // ---- Transitions
  'setlist.joint': {
    title: 'Transition',
    what: 'Shows how this song hands over to the next one.',
    how: 'Drag it to move both songs together. Hold `Alt` to move a whole run.',
    terms: ['transition', 'overlap', 'gap'],
    diagram: 'transition-anatomy',
  },
  'setlist.joint-pick': {
    title: 'Which transition',
    what: 'Picks which saved version plays between these two songs.',
    how: 'Choose from the menu. ★ marks the pair default.',
    terms: ['variant', 'pair-default', 'auto-transition'],
  },
  'setlist.joint-edit': {
    title: 'Edit',
    what: 'Opens this transition in the Transition view. A new one starts with no effects.',
    how: ['Click Edit', 'Change it while it loops', 'Click Save in the bar on top'],
    terms: ['effect'],
  },
  'setlist.joint-more': {
    title: 'More actions',
    what: 'Makes this transition the pair default, renames it, or deletes it.',
    how: 'Click ⋯ to show the actions below the transition.',
    terms: ['pair-default'],
  },
  'setlist.joint-default': {
    title: 'Make pair default',
    what: 'Makes this version play for this song pair in every setlist.',
    how: 'Click. Setlists that picked another version keep it.',
    terms: ['pair-default'],
  },
  'setlist.joint-rename': {
    title: 'Rename transition',
    what: 'Changes the name shown in the transition menu.',
    how: 'Type the new name, then click Rename.',
  },
  'setlist.joint-delete': {
    title: 'Delete transition',
    what: 'Deletes this transition from the library, for every setlist.',
    how: 'Click Delete…, then Delete again to confirm.',
  },

  // ---- Now Playing card
  'setlist.now': {
    title: 'Now Playing',
    what: 'Shows the song playing, where you are in it, and what is next.',
    how: 'Use the buttons and the bar below to move around the set.',
  },
  'setlist.now-seek': {
    title: 'Position',
    what: 'Shows how far into the song you are. Striped parts are transitions.',
    how: 'Click to play from there, or use `←` `→` for 5 seconds (`Shift` for 30).',
    terms: ['overlap'],
  },
  'setlist.now-prev': {
    title: 'Previous',
    what: 'Goes back to the start of this song.',
    how: 'Click. Click again near the start to go to the song before.',
  },
  'setlist.now-play': {
    title: 'Play and pause',
    what: 'Pauses the set, or carries on from where it paused.',
    how: 'Click, or press `Space`.',
  },
  'setlist.now-next': {
    title: 'Next',
    what: 'Skips to the transition into the next song.',
    how: 'Click.',
  },
  'setlist.now-stop': {
    title: 'Stop',
    what: 'Stops the set and unlocks every song.',
    how: 'Click. Play set starts again from the beginning.',
  },
  'setlist.now-up-next': {
    title: 'Up next',
    what: 'Shows the next song, when it comes in, and the transition that brings it.',
    how: 'Watch the countdown. The transition can still be switched until it starts.',
    terms: ['transition'],
  },

  // ---- Library beside the setlist
  'library.panel': {
    title: 'Library',
    what: 'Lists your songs, ready to add to the set.',
    how: 'Double-click a song, or drag it into the setlist.',
    terms: ['library'],
  },
  'library.tree-toggle': {
    title: 'Folders & crates',
    what: 'Shows or hides your library folders and crates.',
    how: 'Click. Pick a folder or crate to list only its songs.',
    terms: ['folder', 'crate'],
  },
  'library.search': {
    title: 'Search songs',
    what: 'Narrows the list to songs whose title, artist, key or BPM matches.',
    how: 'Type part of a name, a key like `8A`, or a tempo like `128`. Clear it to see every song.',
    terms: ['key', 'bpm'],
  },
  'library.columns': {
    title: 'Sort columns',
    what: 'Sorts the songs by title, artist, tempo, key, length or loudness.',
    how: 'Click a heading to sort up, again for down, and a third time for the usual order.',
    terms: ['bpm', 'key', 'lufs'],
  },
  'library.resize': {
    title: 'Resize the library',
    what: 'Makes the library wider or narrower. Wider shows more columns.',
    how: 'Drag the edge. Double-click it to reset.',
  },
  'library.song': {
    title: 'Library song',
    what: 'A song to add. A blue number marks one already in the set, and where.',
    how: 'Double-click to add it at the end, or drag it to a spot in the setlist.',
  },
  'library.uncrate': {
    title: 'Remove from crate',
    what: 'Takes the song out of this crate. It stays in the library.',
    how: 'Click ×.',
    terms: ['crate'],
  },
  'library.all': {
    title: 'All songs',
    what: 'Lists every song in the library.',
    how: 'Click to show them all.',
  },
  'library.unfiled': {
    title: 'Not in a folder',
    what: 'Lists songs that are in no folder.',
    how: 'Click to list them. Drop a song here to take it out of its folder.',
    terms: ['folder'],
  },
  'library.folders-new': {
    title: 'New folder',
    what: 'Makes a folder, inside the selected folder if one is selected.',
    how: 'Click +, then type its name and press `Enter`.',
    terms: ['folder'],
  },
  'library.folder': {
    title: 'Folder',
    what: 'Lists the songs in this folder and the folders inside it.',
    how: 'Click to list them. Drop songs or folders on it to move them in. Double-click to rename.',
    terms: ['folder'],
  },
  'library.folder-add': {
    title: 'New folder inside',
    what: 'Makes a new folder inside this one.',
    how: 'Click +, then type its name and press `Enter`.',
  },
  'library.folder-delete': {
    title: 'Delete folder',
    what: 'Deletes the folder. Its songs and folders move up one level.',
    how: 'Click ×, then Delete to confirm.',
  },
  'library.crates-new': {
    title: 'New crate',
    what: 'Makes an empty crate.',
    how: 'Click +, type its name, then drag songs onto it.',
    terms: ['crate'],
  },
  'library.crate': {
    title: 'Crate',
    what: 'Lists the songs in this crate, in its own order.',
    how: 'Click to list them. Drop songs on it to add them. Double-click to rename.',
    terms: ['crate'],
  },
  'library.crate-delete': {
    title: 'Delete crate',
    what: 'Deletes the crate. Its songs stay in the library.',
    how: 'Click ×, then Delete to confirm.',
  },

  // ---- The bar while a transition is edited (Timeline screen)
  'editor.bar': {
    title: 'Editing a transition',
    what: 'You are changing one transition. It loops while it plays.',
    how: 'Change effects and timing below, then click Save. Drag the ruler to loop part of it.',
    terms: ['transition'],
  },
  'editor.length': {
    title: 'Length',
    what: 'Sets how many bars the two songs play together.',
    how: 'Type a number or use − and +. A negative number makes a gap.',
    terms: ['bar', 'overlap', 'gap'],
    diagram: 'transition-anatomy',
  },
  'editor.keep': {
    title: 'Which end moves',
    what: 'Chooses what moves when you change the length.',
    how: 'End moves: the first song plays on, silent once its audio ends. Start moves: the next song comes in sooner.',
    diagram: 'ripple',
  },
  'editor.extra-decks': {
    title: 'Extra audio',
    what: 'Decks C and D hold extra audio saved with this transition.',
    how: 'Click + Add Deck, then drag audio onto deck C or D. Saving moves any left on A or B there.',
    terms: ['deck', 'clip', 'stems'],
  },
  'editor.save': {
    title: 'Save',
    what: 'Saves the transition, in every setlist that uses it.',
    how: 'Click. An auto transition becomes a new saved one.',
    terms: ['auto-transition'],
  },
  'editor.save-next': {
    title: 'Save & next',
    what: 'Saves, then opens the next transition in the setlist.',
    how: 'Click to work through the set one transition at a time.',
  },
  'editor.variant': {
    title: 'Save as variant…',
    what: 'Keeps the original and saves your changes as another version.',
    how: 'Click, name it, then click Save variant.',
    terms: ['variant'],
  },
  'editor.discard': {
    title: 'Discard',
    what: 'Closes the editor without saving your changes.',
    how: 'Click. The saved transition stays as it was.',
  },
  'editor.preview': {
    title: 'The whole set',
    what: 'The timeline is showing your whole set. Changes here are not kept.',
    how: 'To keep a change, go back to the setlist and edit that transition.',
  },
} satisfies Record<string, Tutorial<GlossaryKey>>;
