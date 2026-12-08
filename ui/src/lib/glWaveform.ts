/**
 * GPU-accelerated WebGL2 dual-band stereo waveform renderer.
 *
 * Uploads each track's peak texels (`PeakTexels`, RGBA8 bytes from the backend) once into a
 * tiled GPU texture and renders every visible clip as a single textured quad whose fragment
 * shader evaluates pixel-column peaks (<250 Hz low-end orange + >=250 Hz mid/high cyan)
 * directly on the GPU.
 */
import type { PeakBucket, PeakTexels } from '../ipc/types';
import { PEAK_TEXEL, peakCount } from './peakTexels.ts';

export interface GlClipDraw {
  trackId: string;
  x0: number;
  y0: number;
  w: number;
  h: number;
  startFrac: number;
  endFrac: number;
  fillRgba: [number, number, number, number];
}

export function packedTextureDimensions(
  bucketCount: number,
  maxTexSize: number,
): { width: number; height: number } {
  const safeMax = Math.max(1, Math.trunc(maxTexSize));
  const safeCount = Math.max(1, Math.trunc(bucketCount));
  const width = Math.min(safeMax, safeCount);
  const height = Math.ceil(safeCount / width);
  return { width, height };
}

/**
 * Packs `[low, mid_high, max(|max|, |min|), rms]` normalized over `[0, 2.0]` into RGBA8 bytes,
 * as the backend's `peak_texels` does (the shader reads only RGB). The reference for the format.
 */
export function encodePeakTexel(b: PeakBucket, out: Uint8Array, byteOffset: number): void {
  const toByte = (v: number) => Math.min(255, Math.max(0, Math.round((Math.max(0, v) * 0.5) * 255)));
  const fallback = Math.max(Math.abs(b.max), Math.abs(b.min));
  out[byteOffset] = toByte(b.low);
  out[byteOffset + 1] = toByte(b.mid_high);
  out[byteOffset + 2] = toByte(fallback);
  out[byteOffset + 3] = toByte(b.rms);
}

/** `texels` padded with zeros to fill a `width` x `height` texture (as they are when they do). */
export function paddedTexels(texels: Uint8Array, width: number, height: number): Uint8Array {
  const size = width * height * PEAK_TEXEL.size;
  if (texels.length === size) return texels;
  const data = new Uint8Array(size);
  data.set(texels.subarray(0, Math.min(texels.length, size)));
  return data;
}

const VERT_SRC = `#version 300 es
precision highp float;
precision highp int;
uniform vec4 uRect;      // x0, y0, w, h in CSS px
uniform vec2 uViewport;  // width, height in CSS px
out vec2 vUv;

void main() {
  vec2 uv = vec2(float(gl_VertexID & 1), float((gl_VertexID >> 1) & 1));
  vUv = uv;
  vec2 px = vec2(uRect.x + uv.x * uRect.z, uRect.y + uv.y * uRect.w);
  vec2 ndc = vec2(
    (px.x / max(1.0, uViewport.x)) * 2.0 - 1.0,
    1.0 - (px.y / max(1.0, uViewport.y)) * 2.0
  );
  gl_Position = vec4(ndc, 0.0, 1.0);
}
`;

const FILL_FRAG_SRC = `#version 300 es
precision highp float;
uniform vec4 uColor;
out vec4 fragColor;
void main() {
  fragColor = uColor;
}
`;

const FRAG_SRC = `#version 300 es
precision highp float;
precision highp int;
uniform sampler2D uPeaks;
uniform int uTexWidth;
uniform int uBuckets;
uniform vec4 uRect;      // x0, y0, w, h in CSS px
uniform vec2 uFracRange; // startFrac, endFrac
uniform float uAmp;
in vec2 vUv;
out vec4 fragColor;

vec3 fetchPeak(int idx) {
  int y = idx / uTexWidth;
  int x = idx - y * uTexWidth;
  return texelFetch(uPeaks, ivec2(x, y), 0).rgb * 2.0;
}

void main() {
  if (uBuckets <= 0 || uRect.z <= 0.0 || uRect.w <= 0.0) {
    discard;
  }

  float halfStep = 0.25 / max(1.0, uRect.z);
  float f0 = mix(uFracRange.x, uFracRange.y, clamp(vUv.x - halfStep, 0.0, 1.0));
  float f1 = mix(uFracRange.x, uFracRange.y, clamp(vUv.x + halfStep, 0.0, 1.0));
  float fn = float(uBuckets);
  int b0 = clamp(int(floor(min(f0, f1) * fn)), 0, uBuckets - 1);
  int b1 = clamp(int(ceil(max(f0, f1) * fn)), b0 + 1, uBuckets);
  int count = b1 - b0;
  int stride = max(1, (count + 31) / 32);

  float lowPeak = 0.0;
  float mhPeak = 0.0;
  float fallbackPeak = 0.0;
  for (int k = 0; k < 32; k++) {
    int bi = b0 + k * stride;
    if (bi >= b1) break;
    vec3 pk = fetchPeak(bi);
    lowPeak = max(lowPeak, pk.r);
    mhPeak = max(mhPeak, pk.g);
    fallbackPeak = max(fallbackPeak, pk.b);
  }

  if (lowPeak == 0.0 && mhPeak == 0.0 && fallbackPeak > 0.0) {
    mhPeak = fallbackPeak;
  }

  float lowH = min(uAmp, lowPeak * uAmp);
  float mhH = min(uAmp, mhPeak * uAmp);
  float distY = abs(vUv.y - 0.5) * uRect.w;

  if (lowH >= mhH) {
    float outerHalf = max(0.5, lowH);
    if (distY > outerHalf) discard;
    if (mhH > 0.25 && distY <= max(0.5, min(mhH, lowH * 0.72))) {
      fragColor = vec4(125.0 / 255.0, 211.0 / 255.0, 252.0 / 255.0, 0.90);
    } else {
      fragColor = vec4(249.0 / 255.0, 115.0 / 255.0, 22.0 / 255.0, 0.84);
    }
  } else {
    float outerHalf = max(0.5, mhH);
    if (distY > outerHalf) discard;
    if (lowH > 0.25 && distY <= max(0.5, min(lowH, mhH * 0.72))) {
      fragColor = vec4(251.0 / 255.0, 146.0 / 255.0, 60.0 / 255.0, 0.90);
    } else {
      fragColor = vec4(56.0 / 255.0, 189.0 / 255.0, 248.0 / 255.0, 0.82);
    }
  }
}
`;

interface TrackTextureEntry {
  bucketsRef: PeakTexels;
  texture: WebGLTexture;
  texWidth: number;
  count: number;
}

export class WebGlWaveformRenderer {
  private gl: WebGL2RenderingContext;
  private program: WebGLProgram;
  private fillProgram: WebGLProgram;
  private vao: WebGLVertexArrayObject | null;
  private maxTexSize: number;

  private uFillRect: WebGLUniformLocation | null;
  private uFillViewport: WebGLUniformLocation | null;
  private uFillColor: WebGLUniformLocation | null;

  private trackCache = new Map<string, TrackTextureEntry>();

  private uRect: WebGLUniformLocation | null;
  private uViewport: WebGLUniformLocation | null;
  private uPeaks: WebGLUniformLocation | null;
  private uTexWidth: WebGLUniformLocation | null;
  private uBuckets: WebGLUniformLocation | null;
  private uFracRange: WebGLUniformLocation | null;
  private uAmp: WebGLUniformLocation | null;

  private constructor(
    gl: WebGL2RenderingContext,
    program: WebGLProgram,
    fillProgram: WebGLProgram,
  ) {
    this.gl = gl;
    this.program = program;
    this.fillProgram = fillProgram;
    this.vao = gl.createVertexArray();
    this.maxTexSize = gl.getParameter(gl.MAX_TEXTURE_SIZE) as number;

    this.uFillRect = gl.getUniformLocation(fillProgram, 'uRect');
    this.uFillViewport = gl.getUniformLocation(fillProgram, 'uViewport');
    this.uFillColor = gl.getUniformLocation(fillProgram, 'uColor');

    this.uRect = gl.getUniformLocation(program, 'uRect');
    this.uViewport = gl.getUniformLocation(program, 'uViewport');
    this.uPeaks = gl.getUniformLocation(program, 'uPeaks');
    this.uTexWidth = gl.getUniformLocation(program, 'uTexWidth');
    this.uBuckets = gl.getUniformLocation(program, 'uBuckets');
    this.uFracRange = gl.getUniformLocation(program, 'uFracRange');
    this.uAmp = gl.getUniformLocation(program, 'uAmp');
  }

  static create(canvas: HTMLCanvasElement): WebGlWaveformRenderer | null {
    const gl = canvas.getContext('webgl2', {
      alpha: false,
      antialias: false,
      depth: false,
      stencil: false,
      preserveDrawingBuffer: true,
    });
    if (!gl) return null;

    const compile = (type: number, src: string): WebGLShader | null => {
      const s = gl.createShader(type);
      if (!s) return null;
      gl.shaderSource(s, src);
      gl.compileShader(s);
      if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) {
        gl.deleteShader(s);
        return null;
      }
      return s;
    };

    const link = (vSrc: string, fSrc: string): WebGLProgram | null => {
      const vs = compile(gl.VERTEX_SHADER, vSrc);
      const fs = compile(gl.FRAGMENT_SHADER, fSrc);
      if (!vs || !fs) {
        if (vs) gl.deleteShader(vs);
        if (fs) gl.deleteShader(fs);
        return null;
      }
      const prog = gl.createProgram();
      if (!prog) return null;
      gl.attachShader(prog, vs);
      gl.attachShader(prog, fs);
      gl.linkProgram(prog);
      gl.deleteShader(vs);
      gl.deleteShader(fs);
      if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
        gl.deleteProgram(prog);
        return null;
      }
      return prog;
    };

    const prog = link(VERT_SRC, FRAG_SRC);
    const fillProg = link(VERT_SRC, FILL_FRAG_SRC);
    if (!prog || !fillProg) {
      if (prog) gl.deleteProgram(prog);
      if (fillProg) gl.deleteProgram(fillProg);
      return null;
    }

    return new WebGlWaveformRenderer(gl, prog, fillProg);
  }

  syncTracks(peaksByTrack: Record<string, PeakTexels>): void {
    const gl = this.gl;
    for (const [id, entry] of this.trackCache) {
      if (!(id in peaksByTrack)) {
        gl.deleteTexture(entry.texture);
        this.trackCache.delete(id);
      }
    }

    for (const [id, buckets] of Object.entries(peaksByTrack)) {
      const prev = this.trackCache.get(id);
      if (prev && prev.bucketsRef === buckets) continue;
      if (prev) gl.deleteTexture(prev.texture);
      const count = peakCount(buckets);
      if (count === 0) {
        this.trackCache.delete(id);
        continue;
      }

      const { width, height } = packedTextureDimensions(count, this.maxTexSize);
      const data = paddedTexels(buckets, width, height);

      const tex = gl.createTexture();
      if (!tex) continue;
      gl.bindTexture(gl.TEXTURE_2D, tex);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
      gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
      gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
      gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, width, height, 0, gl.RGBA, gl.UNSIGNED_BYTE, data);

      this.trackCache.set(id, {
        bucketsRef: buckets,
        texture: tex,
        texWidth: width,
        count,
      });
    }
  }

  render(
    canvas: HTMLCanvasElement,
    widthCss: number,
    heightCss: number,
    dpr: number,
    deckCount: number,
    laneHeight: number,
    clips: GlClipDraw[],
  ): void {
    const gl = this.gl;
    const pixelW = Math.max(1, Math.round(widthCss * dpr));
    const pixelH = Math.max(1, Math.round(heightCss * dpr));
    if (canvas.width !== pixelW || canvas.height !== pixelH) {
      canvas.width = pixelW;
      canvas.height = pixelH;
      canvas.style.height = `${heightCss}px`;
    }

    gl.viewport(0, 0, pixelW, pixelH);
    gl.disable(gl.SCISSOR_TEST);
    gl.clearColor(9 / 255, 9 / 255, 11 / 255, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);

    // Alternating odd deck background (#0d0d10) using GPU scissor-clear
    gl.enable(gl.SCISSOR_TEST);
    gl.clearColor(13 / 255, 13 / 255, 16 / 255, 1);
    for (let idx = 1; idx < deckCount; idx += 2) {
      const topCss = idx * laneHeight;
      const bottomPx = Math.round((topCss + laneHeight) * dpr);
      const yFromBottom = Math.max(0, pixelH - bottomPx);
      const hPx = Math.max(0, Math.round(laneHeight * dpr));
      gl.scissor(0, yFromBottom, pixelW, hPx);
      gl.clear(gl.COLOR_BUFFER_BIT);
    }
    gl.disable(gl.SCISSOR_TEST);

    if (clips.length === 0) return;

    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.bindVertexArray(this.vao);

    // 1. Translucent per-clip song tint
    gl.useProgram(this.fillProgram);
    gl.uniform2f(this.uFillViewport, widthCss, heightCss);
    for (const c of clips) {
      if (c.w <= 0 || c.h <= 0) continue;
      gl.uniform4f(this.uFillRect, c.x0, c.y0, c.w, c.h);
      gl.uniform4f(this.uFillColor, c.fillRgba[0], c.fillRgba[1], c.fillRgba[2], c.fillRgba[3]);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    }

    // 2. Dual-band waveforms on GPU
    gl.useProgram(this.program);
    gl.uniform2f(this.uViewport, widthCss, heightCss);
    gl.uniform1i(this.uPeaks, 0);

    for (const c of clips) {
      const entry = this.trackCache.get(c.trackId);
      if (!entry || c.w <= 0 || c.h <= 0) continue;

      gl.activeTexture(gl.TEXTURE0);
      gl.bindTexture(gl.TEXTURE_2D, entry.texture);
      gl.uniform1i(this.uTexWidth, entry.texWidth);
      gl.uniform1i(this.uBuckets, entry.count);
      gl.uniform4f(this.uRect, c.x0, c.y0, c.w, c.h);
      gl.uniform2f(this.uFracRange, c.startFrac, c.endFrac);
      gl.uniform1f(this.uAmp, (c.h - 6) * 0.5);
      gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
    }

    gl.bindVertexArray(null);
    gl.disable(gl.BLEND);
  }

  dispose(): void {
    const gl = this.gl;
    for (const entry of this.trackCache.values()) {
      gl.deleteTexture(entry.texture);
    }
    this.trackCache.clear();
    if (this.vao) gl.deleteVertexArray(this.vao);
    gl.deleteProgram(this.program);
    gl.deleteProgram(this.fillProgram);
  }
}
