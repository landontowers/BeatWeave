<script lang="ts">
  // The small drawings tutorial cards carry, for ideas about position or time.

  import type { DiagramId } from '../tutorials/types.ts';

  let { id }: { id: DiagramId } = $props();
</script>

<svg viewBox="0 0 268 110" width="268" height="110" role="img" aria-label={id.replace('-', ' ')}>
  {#if id === 'transition-anatomy'}
    <rect class="band" x="112" y="10" width="76" height="68" />
    <rect class="bar a" x="12" y="20" width="176" height="18" rx="4" />
    <rect class="bar b" x="112" y="50" width="144" height="18" rx="4" />
    <text x="20" y="33">Song A</text>
    <text x="200" y="63">Song B</text>
    <text class="mid" x="150" y="94">length: both play</text>
    <path class="dim" d="M112 84v-6M188 84v-6M112 81h76" />
    <text class="note" x="12" y="104">A negative length leaves a gap instead</text>
  {:else if id === 'ramp'}
    <path class="axis" d="M14 86H256" />
    <path class="dash" d="M14 72H60M206 72H256" />
    <path class="curve" d="M60 72C110 72 150 26 206 26" />
    <circle class="dot" cx="60" cy="72" r="4.5" />
    <circle class="dot" cx="206" cy="26" r="4.5" />
    <text x="40" y="62">keyframe</text>
    <text x="176" y="16">keyframe</text>
    <text class="mid" x="132" y="64">ramp</text>
    <text class="note" x="14" y="102">After the last keyframe the effect lets go</text>
  {:else if id === 'stems'}
    <rect class="bar a" x="12" y="40" width="62" height="28" rx="4" />
    <text class="mid" x="43" y="58">Song</text>
    <path class="arrow" d="M80 54H108M102 48l6 6-6 6" />
    <rect class="bar s1" x="118" y="8" width="138" height="20" rx="4" />
    <rect class="bar s2" x="118" y="32" width="138" height="20" rx="4" />
    <rect class="bar s3" x="118" y="56" width="138" height="20" rx="4" />
    <rect class="bar s4" x="118" y="80" width="138" height="20" rx="4" />
    <text x="126" y="22">Vocals</text>
    <text x="126" y="46">Drums</text>
    <text x="126" y="70">Bass</text>
    <text x="126" y="94">Other</text>
  {:else if id === 'beatgrid'}
    <path class="wave" d="M10 55 Q 20 30 30 55 T 50 55 T 70 55 T 90 55 T 110 55 T 130 55 T 150 55 T 170 55 T 190 55 T 210 55 T 230 55 T 250 55" />
    {#each [34, 64, 94, 124, 154, 184, 214, 244] as x, i (x)}
      <path class={i % 4 === 0 ? 'tick big' : 'tick'} d={`M${x} ${i % 4 === 0 ? 18 : 30}V82`} />
    {/each}
    <text x="38" y="16">downbeat</text>
    <text x="158" y="16">downbeat</text>
    <text class="note" x="10" y="102">Each line is a beat; four beats make a bar</text>
  {:else if id === 'tempo-ramp'}
    <rect class="band" x="96" y="8" width="84" height="76" />
    <path class="axis" d="M14 84H256" />
    <path class="curve" d="M14 66H96C136 66 140 28 180 28H256" />
    <text x="20" y="58">140 BPM</text>
    <text x="196" y="20">145 BPM</text>
    <text class="mid" x="138" y="100">tempo moves while both play</text>
  {:else if id === 'ripple'}
    <text x="12" y="18">Before</text>
    <rect class="bar a" x="12" y="24" width="60" height="16" rx="3" />
    <rect class="bar b" x="76" y="24" width="60" height="16" rx="3" />
    <rect class="bar s3" x="140" y="24" width="60" height="16" rx="3" />
    <text x="12" y="66">After</text>
    <rect class="bar a" x="12" y="72" width="84" height="16" rx="3" />
    <rect class="bar b" x="100" y="72" width="60" height="16" rx="3" />
    <rect class="bar s3" x="164" y="72" width="60" height="16" rx="3" />
    <path class="arrow" d="M106 50h24M124 45l6 5-6 5M170 50h24M188 45l6 5-6 5" />
    <text class="note" x="12" y="104">Songs after the change all move by the same amount</text>
  {/if}
</svg>

<style>
  svg {
    display: block;
    width: 268px;
    height: 110px;
    font-family: inherit;
  }

  text {
    fill: var(--text-secondary);
    font-size: 10.5px;
  }

  text.mid {
    text-anchor: middle;
  }

  text.note {
    fill: var(--text-muted);
    font-size: 10px;
  }

  .band {
    fill: color-mix(in srgb, var(--accent-bright) 14%, transparent);
  }

  .bar {
    stroke-width: 1.25;
    fill-opacity: 0.22;
  }

  .bar.a {
    fill: var(--accent-success);
    stroke: var(--accent-success);
  }

  .bar.b {
    fill: var(--accent-bright);
    stroke: var(--accent-bright);
  }

  .bar.s1 {
    fill: #f472b6;
    stroke: #f472b6;
  }

  .bar.s2 {
    fill: var(--accent-loop);
    stroke: var(--accent-loop);
  }

  .bar.s3 {
    fill: #a78bfa;
    stroke: #a78bfa;
  }

  .bar.s4 {
    fill: var(--text-muted);
    stroke: var(--text-muted);
  }

  .axis,
  .dim {
    stroke: var(--border-strong);
    stroke-width: 1;
    fill: none;
  }

  .dash {
    stroke: var(--text-muted);
    stroke-width: 1.25;
    stroke-dasharray: 3 3;
    fill: none;
  }

  .curve {
    stroke: var(--accent-bright);
    stroke-width: 2;
    fill: none;
  }

  .dot {
    fill: var(--bg-canvas);
    stroke: var(--accent-bright);
    stroke-width: 2;
  }

  .arrow {
    stroke: var(--text-secondary);
    stroke-width: 1.5;
    fill: none;
  }

  .wave {
    stroke: color-mix(in srgb, var(--accent-success) 70%, transparent);
    stroke-width: 1.5;
    fill: none;
  }

  .tick {
    stroke: var(--text-muted);
    stroke-width: 1;
  }

  .tick.big {
    stroke: var(--accent-loop);
    stroke-width: 1.5;
  }
</style>
