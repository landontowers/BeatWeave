<script lang="ts">
  import { tutorial } from '../tutorials/tutorial.ts';
  // The setlist's Now Playing card: the song playing, large, with its art, where it is in the
  // song (and where it mixes in and out), the transport, and what comes next.

  import type { SetlistJoint, SetlistSong } from '../ipc/types';
  import { projectStore } from '../stores/project.svelte';
  import { setlistStore } from '../stores/setlist.svelte';

  interface Props {
    songs: SetlistSong[];
    joints: SetlistJoint[];
    /** The playing song's place in `songs`. */
    index: number;
    playing: boolean;
  }

  let { songs, joints, index, playing }: Props = $props();

  const song = $derived(songs[index]);
  const prev = $derived(index > 0 ? songs[index - 1] : null);
  const next = $derived(songs[index + 1] ?? null);
  const joint = $derived(joints[index] ?? null);

  $effect(() => {
    setlistStore.requestCover(song);
    if (next) setlistStore.requestArt(next);
  });

  const cover = $derived(setlistStore.covers[song.hash] ?? setlistStore.art[song.hash] ?? null);
  const start = $derived(song.start_sec);
  const dur = $derived(Math.max(song.duration_sec, 1e-6));
  const now = $derived(projectStore.cursorSec);
  const elapsed = $derived(Math.min(dur, Math.max(0, now - start)));
  /** Until when the previous song still plays under this one. */
  const mixInEnd = $derived(prev ? Math.min(start + dur, prev.start_sec + prev.duration_sec) : start);
  /** Where the next song comes in. */
  const mixOutStart = $derived(next ? Math.max(start, next.start_sec) : start + dur);
  const pct = (sec: number) => `${(Math.min(dur, Math.max(0, sec - start)) / dur) * 100}%`;

  const status = $derived.by(() => {
    if (prev && now < mixInEnd) return `Mixing in from ${prev.title}`;
    if (next && now >= mixOutStart) return `Mixing into ${next.title}`;
    return null;
  });

  function clock(sec: number): string {
    const s = Math.max(0, Math.round(sec));
    const h = Math.floor(s / 3600);
    const m = Math.floor((s % 3600) / 60);
    const ss = String(s % 60).padStart(2, '0');
    return h > 0 ? `${h}:${String(m).padStart(2, '0')}:${ss}` : `${m}:${ss}`;
  }

  function bpm(v: number | null): string {
    if (v === null) return '—';
    return Number.isInteger(v) ? String(v) : v.toFixed(2).replace(/0$/, '');
  }

  function initials(s: SetlistSong): string {
    const words = s.title.replace(/[^\p{L}\p{N} ]/gu, ' ').trim().split(/\s+/);
    return words.slice(0, 2).map((w) => w[0]?.toUpperCase() ?? '').join('') || '♪';
  }

  function transitionLabel(j: SetlistJoint): string {
    if (j.kind === 'saved') return j.transition.name;
    return j.kind === 'auto' ? 'auto transition' : 'fallback transition';
  }

  // ---- Transport

  /** Back to this song's start; from near its start, to the previous song's. */
  function previous() {
    if (elapsed > 3 || !prev) void setlistStore.seek(start);
    else void setlistStore.seek(prev.start_sec);
  }

  function skip() {
    if (next) void setlistStore.seek(next.start_sec);
  }

  function playPause() {
    void (playing ? setlistStore.pause() : setlistStore.playOrResume());
  }

  // ---- Seek bar

  let bar: HTMLDivElement | undefined = $state();
  let hover = $state<number | null>(null);

  function secAt(e: MouseEvent): number {
    const r = bar!.getBoundingClientRect();
    return start + Math.min(1, Math.max(0, (e.clientX - r.left) / r.width)) * dur;
  }

  function seekKeys(e: KeyboardEvent) {
    const step = e.shiftKey ? 30 : 5;
    const to =
      e.key === 'ArrowLeft' ? now - step
      : e.key === 'ArrowRight' ? now + step
      : e.key === 'Home' ? start
      : e.key === 'End' ? mixOutStart
      : null;
    if (to === null) return;
    e.preventDefault();
    e.stopPropagation();
    void setlistStore.seek(Math.min(start + dur, Math.max(start, to)));
  }
</script>

<div class="now" aria-label={`Now playing: ${song.title}`} use:tutorial={'setlist.now'}>
  {#if cover}
    <div class="backdrop" style:background-image={`url(${cover})`} aria-hidden="true"></div>
  {/if}

  <div class="main">
    <div class="cover">
      {#if cover}
        <img src={cover} alt="" draggable="false" />
      {:else}
        <span class="cover-blank" aria-hidden="true">{initials(song)}</span>
      {/if}
    </div>

    <div class="info">
      <div class="eyebrow">
        <span class="bars" class:paused={!playing} aria-hidden="true"><i></i><i></i><i></i></span>
        {playing ? 'Now playing' : 'Paused'}
        <span class="sep">·</span> Song {index + 1} of {songs.length}
        {#if song.deck}<span class="sep">·</span> Deck {song.deck}{/if}
      </div>
      <div class="title" title={song.title}>{song.title}</div>
      <div class="artist">{song.artist ?? song.file}</div>
      <div class="meta">
        <span class="tempo tabular" title="The tempo it plays at here">{bpm(song.body_bpm ?? song.bpm)} BPM</span>
        {#if status}<span class="status">{status}</span>{/if}
      </div>

      <div class="seek">
        <div
          class="bar"
          bind:this={bar}
          role="slider"
          tabindex="0"
          aria-label="Position in the song" use:tutorial={'setlist.now-seek'}
          aria-valuemin={0}
          aria-valuemax={Math.round(dur)}
          aria-valuenow={Math.round(elapsed)}
          aria-valuetext={`${clock(elapsed)} of ${clock(dur)}`}
          title="Click to play from there (← → 5 s, with Shift 30 s)"
          onpointermove={(e) => (hover = secAt(e))}
          onpointerleave={() => (hover = null)}
          onclick={(e) => void setlistStore.seek(secAt(e))}
          onkeydown={seekKeys}
        >
          <div class="track">
            {#if prev && mixInEnd > start}
              <span class="mix" style:left="0" style:width={pct(mixInEnd)} title={`Mixing in from ${prev.title}`}></span>
            {/if}
            {#if next && mixOutStart < start + dur}
              <span
                class="mix"
                style:left={pct(mixOutStart)}
                style:right="0"
                title={`Mixing into ${next.title}`}
              ></span>
            {/if}
            <span class="fill" style:width={pct(now)}></span>
          </div>
          <span class="knob" style:left={pct(now)}></span>
          {#if hover !== null}
            <span class="hover" style:left={pct(hover)}>
              <span class="hover-time tabular">{clock(hover - start)}</span>
            </span>
          {/if}
        </div>
        <div class="times tabular">
          <span>{clock(elapsed)}</span>
          <span>−{clock(dur - elapsed)}</span>
        </div>
      </div>

      <div class="transport">
        <button type="button" class="tbtn" title="Back to the start of this song; again for the previous song" aria-label="Previous" use:tutorial={'setlist.now-prev'} onclick={previous}>
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 5h2v14H6zM20 5v14L9 12z" /></svg>
        </button>
        <button type="button" class="tbtn play" title={playing ? 'Pause (Space)' : 'Resume (Space)'} aria-label={playing ? 'Pause' : 'Resume'} use:tutorial={'setlist.now-play'} onclick={playPause}>
          {#if playing}
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 5h4v14H6zM14 5h4v14h-4z" /></svg>
          {:else}
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M7 4.5v15L20 12z" /></svg>
          {/if}
        </button>
        <button
          type="button"
          class="tbtn"
          title={next ? `Skip to the transition into ${next.title}` : 'This is the last song'}
          aria-label="Next" use:tutorial={'setlist.now-next'}
          aria-disabled={!next}
          onclick={skip}
        >
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 5v14l11-7zM16 5h2v14h-2z" /></svg>
        </button>
        <button type="button" class="tbtn" title="Stop the set" aria-label="Stop" use:tutorial={'setlist.now-stop'} onclick={() => void setlistStore.stop()}>
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6h12v12H6z" /></svg>
        </button>
      </div>
    </div>
  </div>

  {#if next}
    <div class="up-next" use:tutorial={'setlist.now-up-next'}>
      <span class="next-art">
        {#if setlistStore.art[next.hash]}
          <img src={setlistStore.art[next.hash]} alt="" draggable="false" />
        {:else}
          <span class="cover-blank small" aria-hidden="true">{initials(next)}</span>
        {/if}
      </span>
      <span class="next-text">
        <span class="next-label">Up next</span>
        <span class="next-title" title={next.title}>{next.title}</span>
      </span>
      <span class="next-when">
        {#if now < mixOutStart}in <span class="tabular">{clock(mixOutStart - now)}</span>{:else}mixing now{/if}
        {#if joint}<span class="next-via" title={transitionLabel(joint)}> · {transitionLabel(joint)}</span>{/if}
      </span>
    </div>
  {/if}
</div>

<style>
  .now {
    position: relative;
    container-type: inline-size;
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 14px;
    overflow: hidden;
    border-radius: 10px;
    border: 1px solid color-mix(in srgb, var(--accent-success) 45%, var(--border-subtle));
    background: var(--bg-elevated);
    box-shadow: 0 6px 24px rgba(0, 0, 0, 0.35);
    cursor: default;
  }

  .backdrop {
    position: absolute;
    inset: -40px;
    background-size: cover;
    background-position: center;
    filter: blur(36px) saturate(1.4);
    opacity: 0.35;
    pointer-events: none;
  }

  .backdrop::after {
    content: '';
    position: absolute;
    inset: 0;
    background: linear-gradient(180deg, rgba(9, 9, 11, 0.2), rgba(9, 9, 11, 0.75));
  }

  .main {
    position: relative;
    display: grid;
    grid-template-columns: 176px minmax(0, 1fr);
    gap: 16px;
    align-items: stretch;
  }

  @container (max-width: 460px) {
    .main {
      grid-template-columns: 104px minmax(0, 1fr);
      gap: 12px;
    }
    .title {
      font-size: 17px !important;
    }
  }

  .cover {
    width: 100%;
    aspect-ratio: 1;
    align-self: start;
    border-radius: 8px;
    overflow: hidden;
    background: var(--bg-control);
    box-shadow: 0 8px 24px rgba(0, 0, 0, 0.5);
  }

  .cover img,
  .next-art img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }

  .cover-blank {
    width: 100%;
    height: 100%;
    display: flex;
    align-items: center;
    justify-content: center;
    font-size: 40px;
    font-weight: 700;
    color: var(--text-muted);
    background: linear-gradient(135deg, var(--bg-control), var(--bg-panel));
  }

  .cover-blank.small {
    font-size: 11px;
  }

  .info {
    display: flex;
    flex-direction: column;
    min-width: 0;
    gap: 3px;
  }

  .eyebrow {
    display: flex;
    align-items: center;
    gap: 5px;
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--accent-success);
  }

  .sep {
    color: var(--text-muted);
  }

  .eyebrow {
    white-space: nowrap;
    overflow: hidden;
  }

  .bars {
    display: inline-flex;
    align-items: flex-end;
    gap: 1.5px;
    width: 11px;
    height: 10px;
  }

  .bars i {
    flex: 1;
    background: currentColor;
    border-radius: 1px;
    animation: eq 0.9s ease-in-out infinite alternate;
  }

  .bars i:nth-child(2) {
    animation-delay: -0.3s;
  }

  .bars i:nth-child(3) {
    animation-delay: -0.6s;
  }

  .bars.paused i {
    animation: none;
    height: 30%;
  }

  @keyframes eq {
    from {
      height: 20%;
    }
    to {
      height: 100%;
    }
  }

  @media (prefers-reduced-motion: reduce) {
    .bars i {
      animation: none;
      height: 60%;
    }
  }

  .title {
    margin-top: 4px;
    font-size: 21px;
    font-weight: 700;
    line-height: 1.2;
    color: var(--text-primary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .artist {
    font-size: 13px;
    color: var(--text-secondary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .meta {
    display: flex;
    gap: 10px;
    align-items: baseline;
    min-width: 0;
    font-size: 11px;
    color: var(--text-muted);
  }

  .tempo {
    flex-shrink: 0;
    white-space: nowrap;
  }

  .status {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    color: var(--accent-bright);
  }

  /* Seek bar */
  .seek {
    margin-top: auto;
    padding-top: 10px;
  }

  .bar {
    position: relative;
    height: 16px;
    display: flex;
    align-items: center;
    cursor: pointer;
    outline: none;
  }

  .track {
    position: relative;
    width: 100%;
    height: 5px;
    border-radius: 3px;
    overflow: hidden;
    background: rgba(255, 255, 255, 0.12);
    transition: height 0.1s;
  }

  .bar:hover .track,
  .bar:focus-visible .track {
    height: 7px;
  }

  .bar:focus-visible {
    box-shadow: 0 0 0 1px var(--border-focus);
    border-radius: 4px;
  }

  .mix {
    position: absolute;
    top: 0;
    bottom: 0;
    background: repeating-linear-gradient(
      135deg,
      rgba(56, 189, 248, 0.35) 0 3px,
      rgba(56, 189, 248, 0.12) 3px 6px
    );
  }

  .fill {
    position: absolute;
    left: 0;
    top: 0;
    bottom: 0;
    background: var(--accent-success);
    opacity: 0.9;
  }

  .knob {
    position: absolute;
    width: 11px;
    height: 11px;
    margin-left: -5.5px;
    border-radius: 50%;
    background: #fff;
    box-shadow: 0 1px 4px rgba(0, 0, 0, 0.5);
    opacity: 0;
    transition: opacity 0.1s;
    pointer-events: none;
  }

  .bar:hover .knob,
  .bar:focus-visible .knob {
    opacity: 1;
  }

  .hover {
    position: absolute;
    top: 0;
    bottom: 0;
    width: 1px;
    background: rgba(255, 255, 255, 0.5);
    pointer-events: none;
  }

  .hover-time {
    position: absolute;
    bottom: 100%;
    left: 50%;
    transform: translateX(-50%);
    margin-bottom: 3px;
    padding: 1px 5px;
    border-radius: 3px;
    font-size: 10px;
    color: var(--text-primary);
    background: rgba(0, 0, 0, 0.75);
    white-space: nowrap;
  }

  .times {
    display: flex;
    justify-content: space-between;
    margin-top: 2px;
    font-size: 10px;
    color: var(--text-muted);
  }

  /* Transport */
  .transport {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 10px;
    margin-top: 4px;
  }

  .tbtn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 32px;
    height: 32px;
    padding: 0;
    border: none;
    border-radius: 50%;
    color: var(--text-secondary);
    background: transparent;
    cursor: pointer;
  }

  .tbtn svg {
    width: 18px;
    height: 18px;
    fill: currentColor;
  }

  .tbtn:hover {
    color: var(--text-primary);
    background: rgba(255, 255, 255, 0.08);
  }

  .tbtn:focus-visible {
    outline: 1px solid var(--border-focus);
  }

  .tbtn[aria-disabled='true'] {
    opacity: 0.35;
    cursor: default;
  }

  .tbtn.play {
    width: 42px;
    height: 42px;
    color: #09090b;
    background: var(--text-primary);
  }

  .tbtn.play:hover {
    background: #fff;
    transform: scale(1.04);
  }

  .tbtn.play svg {
    width: 20px;
    height: 20px;
  }

  /* Up next */
  .up-next {
    position: relative;
    display: flex;
    align-items: center;
    gap: 10px;
    padding-top: 10px;
    border-top: 1px solid rgba(255, 255, 255, 0.08);
    min-width: 0;
  }

  .next-art {
    flex-shrink: 0;
    width: 32px;
    height: 32px;
    border-radius: 4px;
    overflow: hidden;
    background: var(--bg-control);
  }

  .next-text {
    display: flex;
    flex-direction: column;
    min-width: 0;
    flex: 1;
  }

  .next-label {
    font-size: 9px;
    font-weight: 700;
    letter-spacing: 0.08em;
    text-transform: uppercase;
    color: var(--text-muted);
  }

  .next-title {
    font-size: 12px;
    font-weight: 600;
    color: var(--text-primary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .next-when {
    flex-shrink: 1;
    min-width: 0;
    max-width: 50%;
    font-size: 11px;
    color: var(--text-secondary);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .next-via {
    color: var(--text-muted);
  }
</style>
