import { backendIpc } from '../ipc/client';
import type { RenderOptions } from '../ipc/types';

export interface TransportCallbacks {
  onStatus?: (message: string) => void;
  onError?: (message: string | null) => void;
}

class TransportStore {
  isPlaying = $state(false);
  isPaused = $state(false);
  cursorSec = $state(0);
  cursorBeat = $state(0);
  currentBpm = $state(128.0);
  loopRange = $state(false);
  clickTrack = $state(false);
  soloDeck = $state<string | null>(null);
  mutedDecks = $state<string[]>([]);
  inBeat = $state<number | null>(null);
  outBeat = $state<number | null>(null);

  /** The loop the engine is playing: checked when a range or tempo changes. */
  private playingLoop: { inSec: number; outSec: number } | null = null;
  /** Bumped by each play or stop: a play still waiting on the range's timing gives way to a
   *  later one, so toggling Loop quickly never leaves the engine on an older setting. */
  private playSeq = 0;
  private cursorTimer: number | null = null;
  private hasDocument = false;
  private songBoundaries: number[] = [0];
  private callbacks: TransportCallbacks = {};

  configure(callbacks: TransportCallbacks) {
    this.callbacks = callbacks;
  }

  bindDocument(active: boolean, boundaries: number[], cursorPos?: { sec: number; bpm: number }) {
    this.hasDocument = active;
    this.songBoundaries = boundaries.length > 0 ? boundaries : [0];
    if (cursorPos) {
      this.cursorSec = cursorPos.sec;
      this.currentBpm = cursorPos.bpm;
    }
  }

  get renderOptions(): RenderOptions {
    return {
      block_size: 512,
      click_track: this.clickTrack,
      solo_deck: this.soloDeck,
      muted_decks: this.mutedDecks,
    };
  }

  get hasValidInOut(): boolean {
    return this.inBeat !== null && this.outBeat !== null && this.outBeat - this.inBeat >= 0.25;
  }

  setInOutRange(inBeat: number | null, outBeat: number | null) {
    this.inBeat = inBeat;
    this.outBeat = outBeat;
  }

  pruneDecks(validDecks: string[]) {
    this.mutedDecks = this.mutedDecks.filter((d) => validDecks.includes(d));
    if (this.soloDeck && !validDecks.includes(this.soloDeck)) {
      this.soloDeck = null;
    }
  }

  setLoopEnabled(on: boolean) {
    this.loopRange = on;
  }

  setCursorPreview(beat: number) {
    const clamped = Math.max(0, beat);
    this.cursorBeat = clamped;
    this.cursorSec = (clamped * 60) / (this.currentBpm || 128);
  }

  setInPointAtCursor() {
    const b = Math.max(0, this.cursorBeat);
    const out = this.outBeat === null || this.outBeat <= b ? b + 16 : this.outBeat;
    this.setInOutRange(b, out);
    this.callbacks.onStatus?.(`Set In–Out range: ${b.toFixed(2)}b – ${out.toFixed(2)}b`);
  }

  setOutPointAtCursor() {
    const b = Math.max(0.25, this.cursorBeat);
    const inn = this.inBeat === null || this.inBeat >= b ? Math.max(0, b - 16) : this.inBeat;
    this.setInOutRange(inn, b);
    this.callbacks.onStatus?.(`Set In–Out range: ${inn.toFixed(2)}b – ${b.toFixed(2)}b`);
  }

  clearInOutRange() {
    this.setInOutRange(null, null);
    this.callbacks.onStatus?.('Cleared In–Out range');
  }

  async toggleSoloDeck(deck: string | null) {
    this.soloDeck = deck === null || this.soloDeck === deck ? null : deck;
    if (this.isPlaying) {
      await this.play(this.cursorSec);
    }
  }

  async toggleMuteDeck(deck: string) {
    if (this.mutedDecks.includes(deck)) {
      this.mutedDecks = this.mutedDecks.filter((d) => d !== deck);
    } else {
      this.mutedDecks = [...this.mutedDecks, deck];
    }
    if (this.isPlaying) {
      await this.play(this.cursorSec);
    }
  }

  async toggleClickTrack() {
    this.clickTrack = !this.clickTrack;
    if (this.isPlaying) {
      await this.play(this.cursorSec);
    }
  }

  /**
   * Plays from `startSec` (the cursor by default). With Loop on and an In–Out range, playback
   * stays inside the range: from its start when the cursor is outside it, and back to its start
   * at its end. With Loop on and no range, the whole mix loops. Passing `endSec` (even `null`)
   * plays straight through instead.
   */
  async play(startSec?: number, endSec?: number | null) {
    if (!this.hasDocument) return;
    const seq = ++this.playSeq;
    this.callbacks.onError?.(null);
    let from = startSec ?? this.cursorSec ?? 0;
    let to: number | null = endSec ?? null;
    const looping = this.loopRange && endSec === undefined;
    let loopStart: number | null = looping ? 0 : null;
    this.playingLoop = null;

    if (looping && this.hasValidInOut) {
      try {
        const pIn = await backendIpc.beatToSeconds(this.inBeat!);
        const pOut = await backendIpc.beatToSeconds(this.outBeat!);
        if (seq !== this.playSeq) return;
        if (from < pIn.sec || from >= pOut.sec) {
          from = pIn.sec;
        }
        to = pOut.sec;
        loopStart = pIn.sec;
        this.playingLoop = { inSec: pIn.sec, outSec: pOut.sec };
      } catch {
        // fallback to full range
      }
      if (seq !== this.playSeq) return;
    }

    this.callbacks.onStatus?.(`Starting live playback from ${from.toFixed(1)}s...`);
    try {
      await backendIpc.playRange(from, to, looping, this.renderOptions, loopStart);
      this.isPlaying = true;
      this.isPaused = false;
      this.callbacks.onStatus?.(looping ? 'Looping' : 'Playing');
      this.startCursorPolling();
    } catch (e) {
      const msg = String(e);
      this.callbacks.onError?.(msg);
      this.callbacks.onStatus?.(`Playback error: ${msg}`);
    }
  }

  /** Turns looping on or off; playing carries on, inside the range or past it. */
  async setLoop(on: boolean) {
    if (this.loopRange === on) return;
    this.loopRange = on;
    if (this.isPlaying) await this.play(this.cursorSec);
  }

  toggleLoop() {
    void this.setLoop(!this.loopRange);
  }

  /**
   * While looping, restarts playback when the range moved, or when an edit moved its timing
   * (a tempo change before or inside it), so the loop always covers the beats it shows.
   */
  async refreshLoop() {
    if (!this.isPlaying || !this.loopRange || !this.hasValidInOut) return;
    try {
      const pIn = await backendIpc.beatToSeconds(this.inBeat!);
      const pOut = await backendIpc.beatToSeconds(this.outBeat!);
      const was = this.playingLoop;
      if (was && Math.abs(was.inSec - pIn.sec) < 1e-4 && Math.abs(was.outSec - pOut.sec) < 1e-4) return;
      await this.play(this.cursorSec);
    } catch {
      // nothing playing to adjust
    }
  }

  async seekToBeat(beat: number) {
    if (!this.hasDocument) return;
    const clampedBeat = Math.max(0, beat);
    this.cursorBeat = clampedBeat;
    try {
      const pos = await backendIpc.beatToSeconds(clampedBeat);
      this.cursorSec = pos.sec;
      this.currentBpm = pos.bpm;
      if (this.isPlaying) {
        await this.play(pos.sec);
      } else if (this.isPaused) {
        this.isPaused = false;
        await backendIpc.stopPlayback();
      }
    } catch (e) {
      this.callbacks.onError?.(String(e));
    }
  }

  async togglePlayPause() {
    if (!this.hasDocument) return;
    this.callbacks.onError?.(null);
    try {
      if (this.isPlaying) {
        await backendIpc.pausePlayback(true);
        this.isPlaying = false;
        this.isPaused = true;
      } else if (this.isPaused) {
        await backendIpc.pausePlayback(false);
        this.isPlaying = true;
        this.isPaused = false;
        this.startCursorPolling();
      } else {
        await this.play();
      }
    } catch (e) {
      this.callbacks.onError?.(String(e));
    }
  }

  async stop() {
    this.playSeq++;
    await backendIpc.stopPlayback();
    this.isPlaying = false;
    this.isPaused = false;
    this.stopCursorPolling();
  }

  async skipToMixStart() {
    await this.seekToBeat(0);
  }

  async skipToMixEnd() {
    const end = this.songBoundaries[this.songBoundaries.length - 1] ?? 0;
    await this.seekToBeat(end);
  }

  async skipPrevSong() {
    const cur = this.cursorBeat;
    const prev = [...this.songBoundaries].reverse().find((b) => b < cur - 0.5);
    await this.seekToBeat(prev ?? 0);
  }

  async skipNextSong() {
    const cur = this.cursorBeat;
    const next = this.songBoundaries.find((b) => b > cur + 0.5);
    await this.seekToBeat(next ?? (this.songBoundaries[this.songBoundaries.length - 1] ?? 0));
  }

  private startCursorPolling() {
    this.stopCursorPolling();
    let inFlight = false;
    this.cursorTimer = window.setInterval(async () => {
      if (inFlight) return;
      inFlight = true;
      try {
        const c = await backendIpc.getCursor();
        this.cursorSec = c.sec;
        this.cursorBeat = c.beat;
        this.currentBpm = c.bpm;
        this.isPlaying = c.is_playing;
        if (c.error) {
          this.callbacks.onError?.(c.error);
          this.callbacks.onStatus?.('Playback error');
        }
        if (!c.is_playing) {
          this.stopCursorPolling();
        }
      } catch {
        this.stopCursorPolling();
      } finally {
        inFlight = false;
      }
    }, 33);
  }

  private stopCursorPolling() {
    if (this.cursorTimer !== null) {
      clearInterval(this.cursorTimer);
      this.cursorTimer = null;
    }
  }
}

export const transportStore = new TransportStore();
